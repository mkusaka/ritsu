use vstd::prelude::*;
use std::collections::VecDeque;
include!("support/future_registry.rs");

// scripts/ordered-set.py checks the wrapper expressions and the two
// minimum-key operations. The registry bodies are shared Rust code.
verus! {
fn ordered_len(active:usize,held:usize)->(out:usize)
    requires active+held<=usize::MAX,
    ensures out==active+held,
{
    active+held
}

fn ordered_full(total:usize,limit:usize)->(out:bool)
    ensures out==(total>=limit),
{
    total>=limit
}

fn ordered_first(held:u64,pending:Option<u64>)->(out:bool)
    ensures out==(pending.is_none() || held<pending.unwrap()),
{
    match pending {
        None=>true,
        Some(key)=>held<key,
    }
}
}

verus! {
// The two maps may contain holes left by a completed or panicking poll.
// Each surviving identity remains in precisely one of them.
spec fn ordered_state<E,T>(active:Map<u64,E>,held:Map<u64,T>,next:u64,limit:usize)->bool {
    &&& active.dom().len()+held.dom().len()<=limit
    &&& forall|k:u64| #[trigger] active.contains_key(k) ==> k<next && !held.contains_key(k)
    &&& forall|k:u64| #[trigger] held.contains_key(k) ==> k<next
}

spec fn oldest<E>(q:Map<u64,E>,key:Option<u64>)->bool {
    match key {
        None => q.dom().is_empty(),
        Some(k) => q.contains_key(k) && forall|j:u64| #[trigger] q.contains_key(j) ==> k<=j,
    }
}

proof fn initial_order<E,T>(limit:usize)
    ensures ordered_state(Map::<u64,E>::empty(),Map::<u64,T>::empty(),0,limit),
{}

fn try_admit<E,T>(active:&mut BTreeMap<u64,E>,held:&BTreeMap<u64,T>,next:&mut u64,
    limit:usize,e:E)->(out:Result<(),E>)
    requires ordered_state(old(active)@,held@,*old(next),limit),*old(next)<u64::MAX,
        btree_map_wf(old(active)),btree_map_wf(held),
    ensures btree_map_wf(final(active)),ordered_state(final(active)@,held@,*final(next),limit),
        if old(active)@.dom().len()+held@.dom().len()==limit {
            out==Err::<(),E>(e) && final(active)@==old(active)@ && *final(next)==*old(next)
        } else {
            out==Ok::<(),E>(()) && final(active)@==old(active)@.insert(*old(next),e)
                && *final(next)==*old(next)+1
        },
{
    let n=ordered_len(active.len(),held.len());
    if ordered_full(n,limit) {return Err(e);}
    let k=registry_next(next).unwrap();
    registry_put(active,k,e);
    assert(active@.dom() =~= old(active)@.dom().insert(k));
    Ok(())
}

fn ready_order<E,T>(active:&mut BTreeMap<u64,E>,held:&mut BTreeMap<u64,T>,next:u64,
    limit:usize,k:u64,t:T)
    requires ordered_state(old(active)@,old(held)@,next,limit),old(active)@.contains_key(k),
        btree_map_wf(old(active)),btree_map_wf(old(held)),
    ensures btree_map_wf(final(active)),btree_map_wf(final(held)),
        ordered_state(final(active)@,final(held)@,next,limit),
        final(active)@==old(active)@.remove(k),final(held)@==old(held)@.insert(k,t),
        final(active)@.dom().len()+final(held)@.dom().len()==
            old(active)@.dom().len()+old(held)@.dom().len(),
{
    let _entry=registry_pull(active,k).unwrap();
    registry_put(held,k,t);
    assert(active@.dom() =~= old(active)@.dom().remove(k));
    assert(held@.dom() =~= old(held)@.dom().insert(k));
}
}

verus! {
// BTreeMap::first_entry removes the selected minimum in one traversal.
// Its lookup and removal are modeled by oldest and registry_pull.
fn deliver_order<E,T>(active:&BTreeMap<u64,E>,held:&mut BTreeMap<u64,T>,next:u64,
    limit:usize,first:u64,pending:Option<u64>)->(out:Option<T>)
    requires ordered_state(active@,old(held)@,next,limit),
        btree_map_wf(old(held)),oldest(old(held)@,Some(first)),oldest(active@,pending),
    ensures btree_map_wf(final(held)),ordered_state(active@,final(held)@,next,limit),
        match out {
            Some(value)=>old(held)@[first]==value && final(held)@==old(held)@.remove(first)
                && final(held)@.dom().len()+1==old(held)@.dom().len()
                && forall|k:u64| #[trigger] active@.contains_key(k)
                    || #[trigger] final(held)@.contains_key(k) ==> first<k,
            None=>pending.is_some() && pending.unwrap()<first && final(held)@==old(held)@,
        },
{
    if ordered_first(first,pending) {
        let value=registry_pull(held,first).unwrap();
        assert(held@.dom() =~= old(held)@.dom().remove(first));
        assert forall|k:u64| #[trigger] active@.contains_key(k) || #[trigger] held@.contains_key(k) implies first<k by {
            if held@.contains_key(k) {assert(old(held)@.contains_key(k));}
        }
        Some(value)
    } else {
        assert(active@.contains_key(pending.unwrap()));
        None
    }
}

// A child panic removes one live key. It must not block younger results.
fn failed_poll<E,T>(active:&mut BTreeMap<u64,E>,held:&BTreeMap<u64,T>,next:u64,
    limit:usize,k:u64)->(out:E)
    requires ordered_state(old(active)@,held@,next,limit),old(active)@.contains_key(k),
        btree_map_wf(old(active)),
    ensures btree_map_wf(final(active)),ordered_state(final(active)@,held@,next,limit),
        out==old(active)@[k],final(active)@==old(active)@.remove(k),
        final(active)@.dom().len()+1==old(active)@.dom().len(),
{
    let entry=registry_pull(active,k).unwrap();
    assert(active@.dom() =~= old(active)@.dom().remove(k));
    entry
}
}
fn main(){}
