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
