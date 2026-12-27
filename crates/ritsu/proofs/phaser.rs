use vstd::prelude::*;
#[path = "../src/sync/phaser_steps.rs"]
mod phaser_steps;
use phaser_steps::{enroll, phase_step};

verus! {
fn register(phase:u64,parties:usize,Ghost(active):Ghost<Set<int>>,Ghost(id):Ghost<int>)
    requires active.finite(), active.len()==parties, !active.contains(id),
{
    let mut n=parties;
    let joined=enroll(phase,&mut n);
    if joined {
        assert(phase<u64::MAX);
        assert(n==active.insert(id).len());
    } else {
        assert(phase==u64::MAX || parties==usize::MAX);
        assert(n==active.len());
    }
}

// Relate mutable counters to unique registered identities, including a
// retry that has already arrived or carries a stale phase receipt.
fn refine(phase:u64,parties:usize,arrived:usize,seat:Option<u64>,leave:bool,
          Ghost(active):Ghost<Set<int>>,Ghost(done):Ghost<Set<int>>,Ghost(id):Ghost<int>)
    requires phase<u64::MAX,done.subset_of(active),
        active.contains(id),parties==active.len(),arrived==done.len(),arrived<parties,
        done.contains(id)==(seat==Some(phase)),
{
    let mut p=phase;
    let mut m=parties;
    let mut a=arrived;
    let mut s=seat;
    assert(done.contains(id) ==> done.len()>0);
    let advanced=phase_step(&mut p,&mut m,&mut a,&mut s,leave);
    let ghost members=if leave {active.remove(id)} else {active};
    let ghost joined=if leave {done.remove(id)} else if seat.is_none() {done.insert(id)} else {done};
    assert(m==members.len());
    assert(joined.subset_of(members));
    assert(advanced==(joined.len()==members.len()));
    if advanced {
        assert(a==0 && p==phase+1);
        assert(joined==members) by {
            if joined!=members {
                assert(exists|i:int|members.contains(i) && !joined.contains(i)) by {
                    if !(exists|i:int|members.contains(i) && !joined.contains(i)) {assert(members =~= joined);}
                }
                let other=choose|i:int|members.contains(i) && !joined.contains(i);
                assert(joined.subset_of(members.remove(other)));
                vstd::set_lib::lemma_len_subset(joined,members.remove(other));
            }
        }
    } else {
        assert(a==joined.len() && p==phase);
    }
}
}
fn main(){}
