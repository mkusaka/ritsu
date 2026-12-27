// scripts/shutdown-proof.py projects the two production predicates.
#![allow(dead_code)]
use vstd::prelude::*;
fn main() {}

verus! {
spec fn snapshot(bits:Seq<bool>,caller:Option<usize>,ids:Seq<usize>,n:int)->bool {
    &&& 0<=n<=bits.len()
    &&& ids.len()<=n
    &&& forall|k:int| 0<=k<ids.len() ==> (#[trigger] ids[k])<n
    &&& forall|i:int,j:int| 0<=i<j<ids.len() ==> ids[i]<ids[j]
    &&& forall|id:usize| id<n ==> (#[trigger] ids.contains(id)
        <==> bits[id as int] && Some(id)!=caller)
}

proof fn extend(bits:Seq<bool>,caller:Option<usize>,ids:Seq<usize>,id:usize,add:bool)
    requires snapshot(bits,caller,ids,id as int),id<bits.len(),
        add==(bits[id as int] && Some(id)!=caller),
    ensures snapshot(bits,caller,if add {ids.push(id)} else {ids},id+1),
{
    let next=if add {ids.push(id)} else {ids};
    assert forall|k:int| 0<=k<next.len() implies (#[trigger] next[k])<id+1 by {
        if k<ids.len() {assert(next[k]==ids[k]);}
    }
    assert forall|i:int,j:int| 0<=i<j<next.len() implies next[i]<next[j] by {
        assert(next[i]==ids[i]);
        if j<ids.len() {assert(next[j]==ids[j]);}
    }
    assert forall|v:usize| v<=id implies (#[trigger] next.contains(v)
        <==> bits[v as int] && Some(v)!=caller) by {
        if next.contains(v) {
            let k=choose|k:int| 0<=k<next.len() && next[k]==v;
            if k<ids.len() {
                assert(ids[k]==v);
                assert(ids.contains(v));
            }
        }
        if bits[v as int] && Some(v)!=caller {
            if v<id {
                assert(ids.contains(v));
                let k=choose|k:int| 0<=k<ids.len() && ids[k]==v;
                assert(next[k]==v);
            } else {assert(next[ids.len() as int]==v);}
        }
    }
}

// Expand the range iterator and map index to the observable field.
fn collect(running:&Vec<bool>,caller:Option<usize>)->(ids:Vec<usize>)
    ensures snapshot(running@,caller,ids@,running.len() as int),
{
    let mut ids=Vec::<usize>::new();
    let mut id=0usize;
    while id<running.len()
        invariant snapshot(running@,caller,ids@,id as int),id<=running.len(),
        decreases running.len()-id,
    {
        let add=// FILTER
        ;
        proof {extend(running@,caller,ids@,id,add);}
        if add {ids.push(id);}
        id+=1;
    }
    ids
}

fn absent(running:&Vec<usize>,id:usize)->(all:bool)
    ensures all== !running@.contains(id),
{
    let mut i=0usize;
    while i<running.len()
        invariant i<=running.len(),forall|j:int| 0<=j<i ==> running@[j]!=id,
        decreases running.len()-i,
    {
        let index=running[i];
        if !(// OTHER
        ) {
            assert(running@[i as int]==id);
            return false;
        }
        i+=1;
    }
    true
}

fn join_worker(running:&Vec<usize>,caller:Option<usize>,id:usize,Ghost(bits):Ghost<Seq<bool>>)
    ->(join:bool)
    requires snapshot(bits,caller,running@,bits.len() as int),id<bits.len(),
    ensures join==(Some(id)!=caller && !bits[id as int]),
{
    // JOIN
}

fn finish_worker(flags:&Vec<bool>,caller:Option<usize>,id:usize)->(out:(Vec<usize>,bool))
    requires id<flags.len(),
    ensures snapshot(flags@,caller,out.0@,flags.len() as int),
        out.1==(!flags@[id as int] && Some(id)!=caller),
        out.0@.contains(id)==(flags@[id as int] && Some(id)!=caller),
        Some(id)!=caller ==> out.1!=out.0@.contains(id),
{
    let ids=collect(flags,caller);
    let join=join_worker(&ids,caller,id,Ghost(flags@));
    (ids,join)
}

fn ring(rung:&mut bool)
    ensures *final(rung),
{
    // RING
}

// The cut begins after locking, or after any condvar return and
// reacquisition. None asks for another condvar wait.
fn check_bell(rung:&mut bool,expired:bool)->(decision:Option<bool>)
    ensures *final(rung)==false,
        decision==(if *old(rung) {Some(true)} else if expired {Some(false)} else {None}),
{
    // BELL
}

fn coalesced(rung:&mut bool,expired:bool)
    ensures !*final(rung),
{
    ring(rung);
    ring(rung);
    let first=check_bell(rung,expired);
    assert(first==Some(true));
    let second=check_bell(rung,expired);
    assert(second==(if expired {Some(false)} else {None}));
}

enum Decision<S> { Held(S), Retry, Wait, Timeout }

fn observe<S>(registered:bool,seats:Option<S>)->(result:Option<S>)
    requires registered,
    ensures result==seats,
{ seats }

fn drain_cut<S>(seats:Option<S>,rung:&mut bool,expired:bool)->(out:Decision<S>)
    ensures match seats {
        Some(s)=>out==Decision::Held(s) && *final(rung)==*old(rung),
        None=> !*final(rung) && out==(if *old(rung) {Decision::Retry}
            else if expired {Decision::Timeout} else {Decision::Wait}),
    },
{
    let mut registered=false;
    // DRAIN
}

fn release<S>(held:Option<S>,stopped:bool)->(result:Option<S>)
    requires stopped,
    ensures result==held,
{ held }

fn finish_drain<S>(seats:Option<S>)->(result:Option<S>)
    ensures result==seats,
{
    let mut stopped=false;
    // STOP
}

// A batch is scoped to one inbox. The prefix contains earlier inboxes.
proof fn exact(ids:Seq<usize>,valid:Set<usize>)
    requires ids.no_duplicates(),valid.finite(),ids.to_set().subset_of(valid),
    ensures ids.len()<=valid.len(),ids.len()==valid.len() ==> ids.to_set()==valid,
{
    ids.unique_seq_to_set();
    let got=ids.to_set();
    vstd::set_lib::lemma_len_subset(got,valid);
    if ids.len()==valid.len() {
        assert forall|s:usize| valid.contains(s) implies got.contains(s) by {
            if !got.contains(s) {
                assert(got.insert(s).subset_of(valid));
                vstd::set_lib::lemma_len_subset(got.insert(s),valid);
                assert(got.insert(s).len()==got.len()+1);
            }
        }
        assert(got =~= valid);
    }
}

fn advertise(returned:bool)->(ready:bool)
    requires returned,
    ensures ready,
{ true }

type Batch<T> = (Vec<T>,Vec<usize>);

fn claim_step<T>(prefix:Vec<T>,claims:Vec<usize>,capacity:usize,Ghost(valid):Ghost<Set<usize>>)
    ->(out:Result<Batch<T>,Batch<T>>)
    requires claims@.no_duplicates(),valid.finite(),valid.len()==capacity,
        claims@.to_set().subset_of(valid),prefix.len()+claims.len()<=usize::MAX,
    ensures out.is_ok()==(claims.len()==capacity),
        match out {
            Ok(batch)=>batch==(prefix,claims) && batch.1@.to_set()==valid,
            Err(returned)=>returned==(prefix,claims) && claims.len()<capacity,
        },
{
    proof {exact(claims@,valid);}
    let mut released=false;
    // CLAIM
}

fn settle_inbox<T>(prefix:Vec<T>,claims:Vec<usize>,capacity:usize,Ghost(valid):Ghost<Set<usize>>)
    ->(out:Option<Batch<T>>)
    requires claims@.no_duplicates(),valid.finite(),valid.len()==capacity,
        claims@.to_set().subset_of(valid),prefix.len()+claims.len()<=usize::MAX,
    ensures out.is_some()==(claims.len()==capacity),
        out.is_some() ==> out.unwrap()==(prefix,claims) && out.unwrap().1@.to_set()==valid,
{
    match claim_step(prefix,claims,capacity,Ghost(valid)) {
        Ok(batch)=>finish_drain(Some(batch)),
        Err(_)=>None,
    }
}

fn release_live(live:&mut usize,capacity:Option<usize>)->(rescan:bool)
    requires *old(live)>0,
    ensures *final(live)==*old(live)-1,
{
    // SINGLE
}

fn apply_returns(live:&mut usize,count:usize)
    requires count<=*old(live),
    ensures *final(live)==*old(live)-count,
{
    // APPLY
}

struct Guard { live:usize }

// Each observation is a locked count and the returns removed at this cut.
fn locked_scan(rows:&Vec<(usize,usize)>)->(vacant:bool)
    requires forall|i:int| 0<=i<rows.len() ==> rows@[i].1<=rows@[i].0,
    ensures vacant==(forall|i:int| 0<=i<rows.len() ==> rows@[i].0==rows@[i].1),
{
    let mut held=Vec::<Guard>::new();
    let mut i=0usize;
    while i<rows.len()
        invariant i<=rows.len(),held.len()==i,
            forall|j:int| 0<=j<rows.len() ==> rows@[j].1<=rows@[j].0,
            forall|j:int| 0<=j<i ==> rows@[j].0==rows@[j].1 && held@[j].live==0,
        decreases rows.len()-i,
    {
        // LOCKED
        i+=1;
    }
    true
}
}
