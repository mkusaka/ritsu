use vstd::prelude::*;
include!("support/failure.rs");
include!("shared/visits.rs");
fn main() {}

// Registry::drop traverses slots in index order, skipping holes.
// The exclusive registry cannot be reached from a safe callback. The
// Vec here records the iterator output, not a production allocation.
verus! {
spec fn occupied<T>(slots:Seq<Option<T>>,n:int)->Seq<T>
    decreases n,
{
    if n<=0 {Seq::empty()}
    else {
        let prior=occupied(slots,n-1);
        match slots[n-1] {
            None=>prior,
            Some(job)=>prior.push(job),
        }
    }
}

proof fn occupied_position<T>(slots:Seq<Option<T>>,at:int,n:int)
    requires 0<=at<n<=slots.len(),slots[at].is_some(),
    ensures occupied(slots,at).len()<occupied(slots,n).len(),
        occupied(slots,n)[occupied(slots,at).len() as int]==slots[at].unwrap(),
    decreases n,
{
    let prefix=occupied(slots,n-1);
    if at==n-1 {
        assert(occupied(slots,n)==prefix.push(slots[at].unwrap()));
    } else {
        occupied_position(slots,at,n-1);
        let rank=occupied(slots,at).len() as int;
        assert(rank < prefix.len());
        assert(occupied(slots,n)[rank]==prefix[rank]);
    }
}

#[verifier::spinoff_prover]
fn selected_jobs<T>(slots:&mut Vec<Option<T>>)->(jobs:Vec<T>)
    ensures final(slots).len()==old(slots).len(),
        forall|i:int|0<=i<final(slots).len() ==> (#[trigger] final(slots)@[i]).is_none(),
        jobs@==occupied(old(slots)@,old(slots).len() as int),
{
    let mut jobs=Vec::new();
    let mut i=0usize;
    while i<slots.len()
        invariant
            i<=slots.len(),slots.len()==old(slots).len(),
            jobs@==occupied(old(slots)@,i as int),
            forall|k:int|0<=k<slots.len() ==> #[trigger] slots@[k]==
                if k<i {None} else {old(slots)@[k]},
        decreases slots.len()-i,
    {
        let item=slots[i].take();
        assert(item==old(slots)@[i as int]);
        if let Some(job)=item {jobs.push(job);}
        assert(jobs@==occupied(old(slots)@,i as int+1));
        i+=1;
    }
    jobs
}

#[verifier::spinoff_prover]
fn drop_registry<T,F,R:Fn(T)->Outcome<F>,D:Fn(F)>(slots:&mut Vec<Option<T>>,run:R,dispose:D)
        ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>))
    requires forall|item:T| #[trigger] run.requires((item,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures final(slots).len()==old(slots).len(),
        forall|i:int|0<=i<final(slots).len() ==> (#[trigger] final(slots)@[i]).is_none(),
        out.1@.len()==occupied(old(slots)@,old(slots).len() as int).len(),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        forall|i:int|0<=i<old(slots).len() && (#[trigger] old(slots)@[i]).is_some() ==>
            run.ensures((old(slots)@[i].unwrap(),),out.1@[occupied(old(slots)@,i).len() as int]),
{
    let jobs=selected_jobs(slots);
    let (saved,Ghost(log))=visit_all(jobs,run,dispose);
    proof {
        earliest(log);
        assert forall|i:int|0<=i<old(slots).len() && (#[trigger] old(slots)@[i]).is_some() implies
            run.ensures((old(slots)@[i].unwrap(),),log[occupied(old(slots)@,i).len() as int]) by {
            occupied_position(old(slots)@,i,old(slots).len() as int);
            let rank=occupied(old(slots)@,i).len() as int;
            assert(rank < log.len());
            assert(run.ensures((jobs@[rank],),log[rank]));
        }
    }
    (saved,Ghost(log))
}
}
