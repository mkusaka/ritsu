// The live subset may span two workers. Completed children are already absent.
// Dropping TaskGroup requests cancellation. These postconditions hold after
// the workers actually discharge every selected reservation.
include!("stealing.rs");

verus! {

spec fn cleaned(s: Inbox, group: Set<Job>) -> Inbox {
    Inbox {
        held: s.held.difference(group),
        queued: s.queued.difference(group),
        live: s.held.difference(group).len(),
        ..s
    }
}

// Any first completion has the same final projection, including when the
// first job was still in a closed inbox and never polled.
proof fn first(s: Inbox, group: Set<Job>, j: Job)
    requires group.contains(j),
    ensures
        cleaned(remove(s, j), group.remove(j)) == cleaned(s, group),
        !s.held.contains(j) && !s.queued.contains(j) ==>
            cleaned(s, group.remove(j)) == cleaned(s, group),
{
    assert(remove(s, j).held.difference(group.remove(j)) =~= s.held.difference(group));
    assert(remove(s, j).queued.difference(group.remove(j)) =~= s.queued.difference(group));
    if !s.held.contains(j) && !s.queued.contains(j) {
        assert(s.held.difference(group.remove(j)) =~= s.held.difference(group));
        assert(s.queued.difference(group.remove(j)) =~= s.queued.difference(group));
    }
}

proof fn cleanup(a: Inbox, b: Inbox, group: Set<Job>, cap: nat)
    requires valid(a, cap), valid(b, cap), a.held.disjoint(b.held),
        group.subset_of(a.held.union(b.held)),
    ensures ({
        let x = cleaned(a, group);
        let y = cleaned(b, group);
        &&& valid(x, cap) && valid(y, cap) && x.held.disjoint(y.held)
        &&& x.live + y.live + group.len() == a.live + b.live
        &&& x.held.disjoint(group) && y.held.disjoint(group)
        &&& x.queued.disjoint(group) && y.queued.disjoint(group)
    }),
    decreases group.len(),
{
    if group.len() == 0 {
        assert(a.held.difference(group) =~= a.held);
        assert(b.held.difference(group) =~= b.held);
        assert(a.queued.difference(group) =~= a.queued);
        assert(b.queued.difference(group) =~= b.queued);
    } else {
        let j = group.choose();
        assert(group.contains(j));
        first(a, group, j);
        first(b, group, j);
        if a.held.contains(j) {
            release(a, j, cap);
            assert(!b.held.contains(j) && !b.queued.contains(j));
            assert(group.remove(j).subset_of(remove(a, j).held.union(b.held)));
            cleanup(remove(a, j), b, group.remove(j), cap);
        } else {
            assert(b.held.contains(j) && !a.queued.contains(j));
            release(b, j, cap);
            assert(group.remove(j).subset_of(a.held.union(remove(b, j).held)));
            cleanup(a, remove(b, j), group.remove(j), cap);
        }
    }
}
}

use std::collections::VecDeque;
include!("../src/completion_queue.rs");
macro_rules! checked_group_pop {
    ($publish:item pub fn take_ready<K>($q:ident:&mut VecDeque<K>)->Option<K> $pop:block
     $select:item) => {
        verus! {
            fn take_ready<K>($q:&mut VecDeque<K>)->(out:Option<K>)
                requires old($q)@.len()>0,
                ensures out==Some(old($q)@[0]),final($q)@==old($q)@.drop_first(),
            $pop
        }
    }
}
completion_steps!(checked_group_pop);

verus! {
// Some joined results have already released their worker reservations.
// Filter those out before counting live cleanup obligations.
spec fn reservations<H>(handles:Seq<(H,Ghost<Job>)>,held:Set<Job>)->Set<Job>
    decreases handles.len(),
{
    if handles.len()==0 {Set::<Job>::empty()}
    else {
        let tail=reservations(handles.drop_first(),held);
        let job=handles[0].1@;
        if held.contains(job) {tail.insert(job)} else {tail}
    }
}

proof fn only_held<H>(handles:Seq<(H,Ghost<Job>)>,held:Set<Job>)
    ensures reservations(handles,held).subset_of(held),
    decreases handles.len(),
{
    if handles.len()>0 {only_held(handles.drop_first(),held);}
}

// The first handle has yielded a result. The remainder can be cancelled
// immediately. Keep the first worker's outstanding release separate even
// when the result was visible before its worker returned capacity.
fn collect_oldest<H>(handles:&mut VecDeque<(H,Ghost<Job>)>,
    Ghost(a):Ghost<Inbox>,Ghost(b):Ghost<Inbox>,Ghost(cap):Ghost<nat>)
    ->(out:(H,Ghost<Job>))
    requires valid(a,cap),valid(b,cap),a.held.disjoint(b.held),
        old(handles)@.len()>0,
        !reservations(old(handles)@.drop_first(),a.held.union(b.held)).contains(old(handles)@[0].1@),
    ensures out==old(handles)@[0],final(handles)@==old(handles)@.drop_first(),
        ({
            let held=a.held.union(b.held);
            let prior=reservations(old(handles)@,held);
            let rest=reservations(final(handles)@,held);
            let head=out.1@;
            &&& rest==prior.remove(head)
            &&& prior.len()==rest.len()+(if held.contains(head){1nat}else{0nat})
            &&& cleaned(a,rest).live+cleaned(b,rest).live+rest.len()==a.live+b.live
            &&& cleaned(a,prior).live+cleaned(b,prior).live+prior.len()==a.live+b.live
            &&& cleaned(a,rest).held.disjoint(rest) && cleaned(b,rest).held.disjoint(rest)
        }),
{
    let first=take_ready(handles).unwrap();
    proof {
        let held=a.held.union(b.held);
        let prior=reservations(old(handles)@,held);
        let rest=reservations(handles@,held);
        only_held(old(handles)@,held);
        only_held(handles@,held);
        assert(rest =~= prior.remove(first.1@));
        cleanup(a,b,rest,cap);
        cleanup(a,b,prior,cap);
    }
    first
}
}

// Withdrawal order is an input. No FIFO promise for the compiler's
// destruction of a VecDeque is needed. Each member supplies its pair at
// withdrawal and the terminal result if its worker resolves later.
mod group_drop {
use super::{Inbox,Job,cleaned,cleanup,only_held,reservations,take_ready};
use std::collections::VecDeque;
include!("remote.rs");

verus! {
pub(super) type Member<B,R,O> = ((Option<Option<B>>,Slot<R,O>,Option<R>),Ghost<Job>);
pub(super) type Retired<B,R,O> = ((Option<B>,Slot<R,O>,Option<R>),Ghost<Job>);

pub(super) open spec fn complete<B,R,O>(entry:Member<B,R,O>)->bool {
    match entry.0.1 {
        Slot::Waiting(_)=>entry.0.2.is_some(),
        Slot::Finished(_)=>entry.0.2.is_none() && entry.0.0.is_none(),
        Slot::Taken=>false,
    }
}

pub(super) open spec fn accounts<B,R,O>(entry:Member<B,R,O>,token:Retired<B,R,O>)->bool {
    &&& token.1@==entry.1@
    &&& token.0.0==match entry.0.0 {Some(route)=>route,None=>None}
    &&& token.0.1==entry.0.1
    &&& token.0.2==entry.0.2
}

fn withdraw_member<B,R,O>(entry:Member<B,R,O>)->(out:Retired<B,R,O>)
    requires complete(entry),
    ensures accounts(entry,out),
{
    let ((mut worker,mut slot,later),job)=entry;
    let (wake,prior)=withdraw_pair(&mut worker,&mut slot);
    let rejected=if let Some(value)=later {
        let (retired,delivery)=resolve_pair(&mut worker,&mut slot,value);
        assert(retired.is_none());
        let Err(result)=delivery else {assert(false);unreachable!()};
        if cfg!(lose_group_payload_control) {None} else {Some(result)}
    } else {None};
    assert(worker.is_none() && slot==Slot::<R,O>::Taken);
    ((wake,prior,rejected),job)
}

proof fn same_live_set<B,R,O>(source:Seq<Member<B,R,O>>,log:Seq<Retired<B,R,O>>,held:Set<Job>)
    requires source.len()==log.len(),
        forall|i:int|0<=i<source.len() ==> #[trigger] accounts(source[i],log[i]),
    ensures reservations(source,held)==reservations(log,held),
    decreases source.len(),
{
    if source.len()>0 {
        let rest=source.drop_first();
        let tokens=log.drop_first();
        assert(accounts(source[0],log[0]));
        assert forall|i:int|0<=i<rest.len() implies #[trigger] accounts(rest[i],tokens[i]) by {
            assert(accounts(source[i+1],log[i+1]));
        }
        same_live_set(rest,tokens,held);
    }
}

// Withdrawal never consumes a worker charge. Project the live set
// through all moved tokens before invoking the two-worker cleanup rule.
#[verifier::spinoff_prover]
pub(super) fn retire_members<B,R,O>(handles:&mut VecDeque<Member<B,R,O>>,
        Ghost(a):Ghost<Inbox>,Ghost(b):Ghost<Inbox>,Ghost(cap):Ghost<nat>)
        ->(out:Vec<Retired<B,R,O>>)
    requires super::valid(a,cap),super::valid(b,cap),a.held.disjoint(b.held),
        forall|i:int|0<=i<old(handles)@.len() ==> #[trigger] complete(old(handles)@[i]),
    ensures final(handles)@.len()==0,out.len()==old(handles)@.len(),
        forall|i:int|0<=i<out.len() ==> #[trigger] accounts(old(handles)@[i],out@[i]),
        ({
            let held=a.held.union(b.held);
            let due=reservations(out@,held);
            &&& due==reservations(old(handles)@,held)
            &&& cleaned(a,due).live+cleaned(b,due).live+due.len()==a.live+b.live
            &&& cleaned(a,due).held.disjoint(due) && cleaned(b,due).held.disjoint(due)
        }),
{
    let ghost source=handles@;
    let mut log=Vec::<Retired<B,R,O>>::new();
    while handles.len()>0
        invariant source==old(handles)@,log.len()+handles@.len()==source.len(),
            forall|i:int|0<=i<source.len() ==> #[trigger] complete(source[i]),
            forall|i:int|0<=i<log.len() ==> #[trigger] accounts(source[i],log@[i]),
            forall|i:int|0<=i<handles@.len() ==> #[trigger] handles@[i]==source[log.len()+i],
        decreases handles@.len(),
    {
        let ghost original=handles@;
        let ghost prior=log@;
        let member=take_ready(handles).unwrap();
        assert(member==source[prior.len() as int]);
        let token=withdraw_member(member);
        log.push(token);
        proof {
            assert forall|i:int|0<=i<log.len() implies #[trigger] accounts(source[i],log@[i]) by {
                if i<prior.len() {
                    assert(accounts(source[i],prior[i]));
                } else {
                    assert(i==prior.len() && log@[i]==token);
                }
            }
            assert forall|i:int|0<=i<handles@.len() implies
                #[trigger] handles@[i]==source[log.len()+i] by {
                assert(handles@[i]==original[i+1]);
            }
        }
    }
    proof {
        let held=a.held.union(b.held);
        same_live_set(source,log@,held);
        only_held(log@,held);
        cleanup(a,b,reservations(log@,held),cap);
    }
    log
}

pub(super) open spec fn ready<B,R,O>(entry:Member<B,R,O>)->bool {
    &&& complete(entry)
    &&& entry.0.1 is Finished
}

pub(super) open spec fn observed_job<B,R,O>(entry:Member<B,R,O>,item:(R,Ghost<Job>))->bool {
    &&& entry.0.1==Slot::<R,O>::Finished(item.0)
    &&& item.1@==entry.1@
}

// At each successful wait the child is still attached until observation.
// The production front_mut()? on a nonempty deque is modeled by index zero.
fn take_completed<B,R,O>(handles:&mut VecDeque<Member<B,R,O>>)->(item:(R,Ghost<Job>))
    requires old(handles)@.len()>0,ready(old(handles)@[0]),
    ensures observed_job(old(handles)@[0],item),final(handles)@==old(handles)@.drop_first(),
{
    let ghost prior=handles@;
    let front=&mut handles[0];
    let (slot,unused)=observe(&mut front.0.1,None);
    let Slot::Finished(value)=slot else {assert(false);unreachable!()};
    assert(unused.is_none());
    if cfg!(skip_consumed_member_control) {return (value,front.1);}
    assert(handles@[0].0.1==Slot::<R,O>::Taken);
    assert(handles@[0].1==prior[0].1);
    assert(handles@.drop_first() =~= prior.drop_first());
    let head=take_ready(handles).unwrap();
    (value,head.1)
}

#[verifier::spinoff_prover]
pub(super) fn collect_prefix<B,R,O>(handles:&mut VecDeque<Member<B,R,O>>,count:usize)
    ->(items:Vec<(R,Ghost<Job>)>)
    requires count<=old(handles)@.len(),
        forall|i:int|0<=i<count ==> #[trigger] ready(old(handles)@[i]),
    ensures items.len()==count,final(handles)@.len()+count==old(handles)@.len(),
        forall|i:int|0<=i<count ==> #[trigger] observed_job(old(handles)@[i],items@[i]),
        forall|i:int|0<=i<final(handles)@.len() ==> #[trigger] final(handles)@[i]==old(handles)@[count+i],
{
    let ghost source=handles@;
    let mut items=Vec::<(R,Ghost<Job>)>::new();
    while items.len()<count
        invariant source==old(handles)@,items.len()<=count<=source.len(),
            items.len()+handles@.len()==source.len(),
            forall|i:int|0<=i<count ==> #[trigger] ready(source[i]),
            forall|i:int|0<=i<items.len() ==> #[trigger] observed_job(source[i],items@[i]),
            forall|i:int|0<=i<handles@.len() ==> #[trigger] handles@[i]==source[items.len()+i],
        decreases count-items.len(),
    {
        let ghost before=handles@;
        let ghost prior=items@;
        assert(before[0]==source[prior.len() as int]);
        assert(ready(source[prior.len() as int]));
        let result=take_completed(handles);
        items.push(result);
        proof {
            assert forall|i:int|0<=i<items.len() implies #[trigger] observed_job(source[i],items@[i]) by {
                if i<prior.len() {
                    assert(observed_job(source[i],prior[i]));
                } else {
                    assert(i==prior.len() && items@[i]==result);
                }
            }
            assert forall|i:int|0<=i<handles@.len() implies
                #[trigger] handles@[i]==source[items.len()+i] by {
                assert(handles@[i]==before[i+1]);
            }
        }
    }
    items
}

// A borrowed wait installed an observer, returned Pending and was then
// dropped with its group. Resolution can precede removal, occur between
// removal and withdrawal or follow both.
#[verifier::spinoff_prover]
fn abandon_pending<B,R,O>(entry:Member<B,R,O>,observer:O,early:bool,middle:bool)
    ->(out:(Slot<R,O>,Option<B>,Option<O>,Option<O>,Retired<B,R,O>))
    requires complete(entry),entry.0.1 is Waiting,
    ensures out.0==entry.0.1,out.4.1@==entry.1@,
        if early {
            &&& out.1==match entry.0.0 {Some(w)=>w,None=>None}
            &&& out.2==Some(observer) && out.3.is_none()
            &&& out.4.0.0.is_none() && out.4.0.2.is_none()
            &&& out.4.0.1==Slot::<R,O>::Finished(entry.0.2.unwrap())
        } else if middle {
            &&& out.1==match entry.0.0 {Some(w)=>w,None=>None}
            &&& out.2.is_none() && out.3==Some(observer)
            &&& out.4.0.0.is_none() && out.4.0.2.is_none()
            &&& out.4.0.1==Slot::<R,O>::Finished(entry.0.2.unwrap())
        } else {
            &&& out.1.is_none() && out.2.is_none() && out.3==Some(observer)
            &&& out.4.0.0==match entry.0.0 {Some(w)=>w,None=>None}
            &&& out.4.0.1==Slot::<R,O>::Waiting(None) && out.4.0.2==entry.0.2
        },
{
    let ((mut worker,mut slot,mut later),job)=entry;
    let (previous,unused)=observe(&mut slot,Some(observer));
    assert(unused.is_none());
    let (released,signal)=if early {
        let value=later.take().unwrap();
        let (old,result)=resolve_pair(&mut worker,&mut slot,value);
        let Ok(wake)=result else {assert(false);unreachable!()};
        (old,wake)
    } else {(None,None)};
    let removed=if cfg!(leave_borrowed_observer_control) {None} else {unregister(&mut slot)};
    assert(!early ==> removed==Some(observer));
    let (released,signal)=if !early && middle {
        let value=later.take().unwrap();
        let (old,result)=resolve_pair(&mut worker,&mut slot,value);
        let Ok(wake)=result else {assert(false);unreachable!()};
        (old,wake)
    } else {(released,signal)};
    let token=withdraw_member(((worker,slot,later),job));
    (previous,released,signal,removed,token)
}

// abort_all visits each receipt but keeps the deque intact. A release may
// have already consumed the worker route at the cut for a particular member.
spec fn requested<B,R,O>(old_member:Member<B,R,O>,current:Member<B,R,O>,wake:Option<B>)->bool {
    &&& current.0.0.is_none()
    &&& current.0.1==old_member.0.1 && current.0.2==old_member.0.2
    &&& current.1==old_member.1
    &&& wake==match old_member.0.0 {Some(w)=>w,None=>None}
}

#[verifier::spinoff_prover]
fn request_all<B,R,O>(handles:&mut VecDeque<Member<B,R,O>>)->(log:Vec<Option<B>>)
    ensures final(handles)@.len()==old(handles)@.len(),log.len()==old(handles)@.len(),
        forall|i:int|0<=i<log.len() ==>
            #[trigger] requested(old(handles)@[i],final(handles)@[i],log@[i]),
{
    let ghost source=handles@;
    let mut log=Vec::<Option<B>>::new();
    while log.len()<handles.len()
        invariant source==old(handles)@,source.len()==handles@.len(),log.len()<=source.len(),
            forall|i:int|0<=i<log.len() ==> #[trigger] requested(source[i],handles@[i],log@[i]),
            forall|i:int|log.len()<=i<source.len() ==> #[trigger] handles@[i]==source[i],
        decreases source.len()-log.len(),
    {
        let ghost prior=handles@;
        let ghost before=log@;
        let index=log.len();
        assert(prior[index as int]==source[index as int]);
        let child=&mut handles[index];
        let wake=disarm(&mut child.0.0);
        log.push(wake);
        proof {
            assert forall|i:int|0<=i<log.len() implies
                #[trigger] requested(source[i],handles@[i],log@[i]) by {
                if i<index {
                    assert(requested(source[i],prior[i],before[i]));
                    assert(handles@[i]==prior[i]);
                } else {
                    assert(i==index && log@[i]==wake);
                }
            }
            assert forall|i:int|log.len()<=i<source.len() implies #[trigger] handles@[i]==source[i] by {
                assert(prior[i]==source[i]);
            }
        }
    }
    log
}

// Repeated requests cannot produce a second wake. Subsequent withdrawal
// still owns the original observer, result and late worker payload.
#[verifier::spinoff_prover]
fn repeated_requests<B,R,O>(handles:&mut VecDeque<Member<B,R,O>>)
    ->(out:(Vec<Option<B>>,Vec<Option<B>>))
    requires forall|i:int|0<=i<old(handles)@.len() ==> #[trigger] complete(old(handles)@[i]),
    ensures out.0.len()==old(handles)@.len(),out.1.len()==out.0.len(),
        final(handles)@.len()==old(handles)@.len(),
        forall|i:int|0<=i<out.0.len() ==> (
            #[trigger] requested(old(handles)@[i],final(handles)@[i],out.0@[i])
            && complete(final(handles)@[i]) && out.1@[i].is_none()),
{
    let ghost source=handles@;
    let first=request_all(handles);
    let ghost mid=handles@;
    let second=request_all(handles);
    proof {
        assert forall|i:int|0<=i<source.len() implies
            #[trigger] requested(source[i],handles@[i],first@[i])
            && complete(handles@[i]) && second@[i].is_none() by {
            assert(complete(source[i]));
            assert(requested(source[i],mid[i],first@[i]));
            assert(requested(mid[i],handles@[i],second@[i]));
        }
    }
    (first,second)
}
}
}
