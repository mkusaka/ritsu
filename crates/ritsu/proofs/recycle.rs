include!("readiness.rs");

include!("support/cache_return.rs");
verus! {
// Intervening borrowers may reorder other entries. Only the suffix
// produced by this return can be claimed by the immediate next pop.
fn return_and_claim(cache:&mut Vec<Vec<u8>>,mut dirty:Vec<u8>)->(clean:Vec<u8>)
    requires old(cache).len()<usize::MAX,
    ensures final(cache)@==old(cache)@,clean.len()==dirty.len(),
        forall|j:int|0<=j<clean.len() ==> #[trigger] clean@[j]==0,
{
    clear_bytes(dirty.as_mut_slice());
    recycle(cache,dirty);
    let clean=checkout(cache).unwrap();
    assert(cache@ =~= old(cache)@);
    clean
}
}

verus! {
// A pool return adds one free credit or hands the same credit and
// callback to the oldest live ticket, preserving every other observer.
pub open spec fn granted_to_first<W>(before:Map<u128,W>,after:Map<u128,W>,
    free:usize,next:usize,grant:Option<(u128,W)>)->bool {
    match grant {
        None=>before.is_empty() && after==before && next==free+1,
        Some((id,w))=>next==free && before.contains_key(id) && before[id]==w
            && after==before.remove(id)
            && forall|k:u128| #[trigger] before.contains_key(k) ==> id<=k,
    }
}
}

mod permissions {
    include!("credit.rs");
    verus! {
        pub fn release<W>(q:&mut BTreeMap<u128,W>,free:&mut usize)->(grant:Option<(u128,W)>)
            requires btree_map_wf(old(q)), *old(free)<usize::MAX,
            ensures btree_map_wf(final(q)),
                *final(free)+(if grant.is_some(){1int}else{0int})==*old(free)+1,
                grant.is_none()==old(q)@.is_empty(),
                super::granted_to_first(old(q)@,final(q)@,*old(free),*final(free),grant),
        {
            give(q,free,false)
        }

        pub fn cancel_selected<W>(q:&mut BTreeMap<u128,W>,id:u128,free:&mut usize)
            ->(grant:Option<(u128,W)>)
            requires btree_map_wf(old(q)),*old(free)<usize::MAX,!old(q)@.contains_key(id),
            ensures btree_map_wf(final(q)),
                super::granted_to_first(old(q)@,final(q)@,*old(free),*final(free),grant),
                *final(free)+(if grant.is_some(){1int}else{0int})==*old(free)+1,
        {
            let mut ticket=Some(id);
            let (old_waker,wake)=cancel_credit(q,&mut ticket,free,false);
            assert(old_waker.is_none());
            assert(old(q)@.remove(id) =~= old(q)@);
            wake
        }

        // held counts every physical permit, including the ones between
        // credit and cache updates. Only issued buffers are outside the free list.
        spec fn inventory<W>(q:Map<u128,W>,live:Set<u128>,next:u128,free:usize,
            issued:nat,claiming:nat,returning:nat,cache:nat,capacity:usize)->bool {
            &&& balanced(q,live,next,free,issued+claiming+returning,capacity)
            &&& cache+issued==capacity
        }

        proof fn conservation<W>(q:Map<u128,W>,live:Set<u128>,next:u128,free:usize,
            issued:nat,claiming:nat,returning:nat,cache:nat,capacity:usize)
            requires inventory(q,live,next,free,issued,claiming,returning,cache,capacity),
            ensures super::covered(cache,free,(live.len()-q.dom().len()) as nat,claiming,returning),
        {
            vstd::set_lib::lemma_len_subset(q.dom(),live);
        }

        fn cancel_waiter<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,free:&mut usize,
            next:u128,capacity:usize,Ghost(live):Ghost<Set<u128>>,Ghost(issued):Ghost<nat>,
            Ghost(h):Ghost<nat>,Ghost(u):Ghost<nat>,Ghost(len):Ghost<nat>)->(out:(Option<W>,Option<(u128,W)>))
            requires btree_map_wf(old(q)),old(ticket).is_some(),live.contains(old(ticket).unwrap()),
                inventory(old(q)@,live,next,*old(free),issued,h,u,len,capacity),
            ensures inventory(final(q)@,live.remove(old(ticket).unwrap()),next,*final(free),issued,h,u,len,capacity),
                final(ticket).is_none(),
        {
            drop_credit(q,ticket,free,next,capacity,Ghost(live),Ghost(issued+h+u))
        }

        fn wait_for_buffer<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
            free:&mut usize,wake:W,capacity:usize,Ghost(live):Ghost<Set<u128>>,Ghost(issued):Ghost<nat>,
            Ghost(h):Ghost<nat>,Ghost(u):Ghost<nat>,Ghost(len):Ghost<nat>)->(out:(bool,Option<W>))
            requires btree_map_wf(old(q)),*old(next)<u128::MAX,
                old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
                inventory(old(q)@,live,*old(next),*old(free),issued,h,u,len,capacity),
            ensures inventory(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),
                *final(free),issued,if out.0{h+1}else{h},u,len,capacity),
                out.0 ==> len>0,
        {
            let out=attempt(q,next,ticket,free,wake,Ghost(live),Ghost(issued+h+u),capacity);
            proof {
                if out.0 {
                    conservation(q@,advance(live,*old(ticket),*ticket),*next,*free,issued,h+1,u,len,capacity);
                }
            }
            out
        }

        pub fn reserve(free:&mut usize)->(ok:bool)
            ensures ok==(*old(free)>0), *final(free)+(if ok{1int}else{0int})==*old(free),
        { take_signal(free) }
    }
}
use std::collections::BTreeMap;
use vstd::std_specs::btree::btree_map_wf;
verus! {
fn publish_return<W>(q:&mut BTreeMap<u128,W>,free:&mut usize,
    Ghost(len):Ghost<nat>,Ghost(s):Ghost<nat>,Ghost(h):Ghost<nat>,Ghost(u):Ghost<nat>)
    ->(grant:Option<(u128,W)>)
    requires btree_map_wf(old(q)),len<=usize::MAX,covered(len,*old(free),s,h,u+1),
    ensures btree_map_wf(final(q)),
        granted_to_first(old(q)@,final(q)@,*old(free),*final(free),grant),
        covered(len,*final(free),if grant.is_some(){s+1}else{s},h,u),
{
    permissions::release(q,free)
}

fn reserve_buffer(free:&mut usize,Ghost(len):Ghost<nat>,Ghost(s):Ghost<nat>,
    Ghost(h):Ghost<nat>,Ghost(u):Ghost<nat>)->(ok:bool)
    requires covered(len,*old(free),s,h,u),
    ensures ok==(*old(free)>0), covered(len,*final(free),s,if ok{h+1}else{h},u),
{
    permissions::reserve(free)
}

fn claim_buffer<T>(cache:&mut Vec<T>,free:usize,
    Ghost(s):Ghost<nat>,Ghost(h):Ghost<nat>,Ghost(u):Ghost<nat>)->(buf:T)
    requires covered(old(cache)@.len(),free,s,h+1,u),
    ensures covered(final(cache)@.len(),free,s,h,u),buf==old(cache)@.last(), final(cache)@==old(cache)@.drop_last(),
{
    checkout(cache).unwrap()
}
}

verus! {
// The integrated cache keeps h and u internal to a single critical section.
// These functions discharge the pop precondition before the mutex opens.
fn return_locked<W>(cache:&mut Vec<Vec<u8>>,dirty:Vec<u8>,q:&mut BTreeMap<u128,W>,
    free:&mut usize,Ghost(s):Ghost<nat>)->(grant:Option<(u128,W)>)
    requires old(cache).len()<usize::MAX,btree_map_wf(old(q)),
        covered(old(cache)@.len(),*old(free),s,0,0),
    ensures btree_map_wf(final(q)),
        granted_to_first(old(q)@,final(q)@,*old(free),*final(free),grant),
        covered(final(cache)@.len(),*final(free),if grant.is_some(){s+1}else{s},0,0),
        final(cache)@.len()==old(cache)@.len()+1, final(cache)@.drop_last()==old(cache)@, final(cache)@.last().len()==dirty.len(),
        forall|j:int|0<=j<dirty.len() ==> #[trigger] final(cache)@.last()@[j]==0,
{
    cache_return(cache,dirty,*free,Ghost(s),Ghost(0),Ghost(0));
    publish_return(q,free,Ghost(cache@.len()),Ghost(s),Ghost(0),Ghost(0))
}

fn try_locked<T>(cache:&mut Vec<T>,free:&mut usize,Ghost(s):Ghost<nat>)->(out:Option<T>)
    requires covered(old(cache)@.len(),*old(free),s,0,0),
    ensures covered(final(cache)@.len(),*final(free),s,0,0),
        if *old(free)>0 {
            out==Some(old(cache)@.last()) && final(cache)@==old(cache)@.drop_last()
        } else {out.is_none() && final(cache)@==old(cache)@},
{
    if reserve_buffer(free,Ghost(cache@.len()),Ghost(s),Ghost(0),Ghost(0)) {
        Some(claim_buffer(cache,*free,Ghost(s),Ghost(0),Ghost(0)))
    } else {None}
}
}

verus! {
// A returned loan can select a waiter that drops before its next
// successful poll. The detached callback remains with the releaser.
// No second push occurs when the selected credit moves to its successor.
fn return_then_cancel<W>(cache:&mut Vec<Vec<u8>>,dirty:Vec<u8>,q:&mut BTreeMap<u128,W>,
    free:&mut usize,Ghost(s):Ghost<nat>)->(out:((u128,W),Option<(u128,W)>))
    requires old(cache).len()<usize::MAX,btree_map_wf(old(q)),!old(q)@.is_empty(),
        old(cache)@.len()==*old(free)+s,
    ensures btree_map_wf(final(q)),
        granted_to_first(old(q)@,old(q)@.remove(out.0.0),*old(free),*old(free),Some(out.0)),
        granted_to_first(old(q)@.remove(out.0.0),final(q)@,*old(free),*final(free),out.1),
        out.1.is_some() ==> out.0.0<out.1.unwrap().0,
        final(cache)@.len()==*final(free)+s+(if out.1.is_some(){1int}else{0int}),
        final(cache)@.len()==old(cache)@.len()+1,
        final(cache)@.drop_last()==old(cache)@,final(cache)@.last().len()==dirty.len(),
        forall|j:int|0<=j<dirty.len() ==> #[trigger] final(cache)@.last()@[j]==0,
{
    let (id,detached)=return_locked(cache,dirty,q,free,Ghost(s)).unwrap();
    let ghost rest=q@;
    assert(!rest.contains_key(id));
    let next=permissions::cancel_selected(q,id,free);
    proof {
        if next.is_some() {
            let other=next.unwrap().0;
            assert(rest.contains_key(other));
            assert(old(q)@.contains_key(other));
            assert(id<other);
        }
    }
    let relay=if cfg!(erase_relay_control) {None} else {next};
    assert(relay.is_some()==next.is_some());
    ((id,detached),relay)
}
}
