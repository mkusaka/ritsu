// Ownership for all executable prefixes without a supplied failure trace.
// Retry progress separately consumes the actual observations because
// the pinned wrapper passes expected to update_fail.

mod physical {
include!("strong_create.rs");

include!("../proofs/support/clone_prefix.rs");
verus! {
// Drop the fresh credit if present and consume the original after the
// outstanding loan ends. Abandonment requires no synthetic cleanup.
fn close_prefix<T>(value:T,budget:usize)->(out:T)
    requires size_of::<Allocation<T>>()>0,
    ensures out==value,
{
    let (p,Tracked(mut s),Tracked(root),Tracked(mut view))=create(value);
    proof {root.agree(&s.credit);}
    let loan=&ptr_ref(p as *const Allocation<T>,Tracked(root.borrow())).value;
    let trial=clone_prefix(p,Tracked(&mut s),Tracked(&root),Tracked(&mut view),budget);
    if let Ok(Some(extra))=trial {
        let Tracked(after)=release(p,Tracked(s),extra,Tracked(&mut view),|_ignored:T| ()).unwrap_err();
        proof {s=after;}
    }
    assert(s.n==1);
    let still_live=use_ref(loan);
    assert(*still_live==value);
    release(p,Tracked(s),Tracked(root),Tracked(&mut view),|v:T|->(x:T) ensures x==v, {v}).unwrap()
}

// Replay the failed decisions in order, passing the final observed
// value into the actual checked retain on the same allocation.
fn resume<T>(p:*mut Allocation<T>,Tracked(pool):Tracked<&mut Pool<T>>,
    Tracked(root):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,
    mut previous:usize,observed:Vec<usize>,Ghost(trace):Ghost<Seq<super::retry::Attempt<usize>>>)
    ->(out:Option<Tracked<Share<T>>>)
    requires linked(p,old(pool)),owns(old(pool),root),trace.len()==observed.len(),
        super::retry::losses(trace,0,trace.len()-1),previous==trace[0].expected,
        forall|i:int| 0<=i<trace.len() ==> #[trigger] trace[i].order==observe_order() &&
            0<trace[i].expected<usize::MAX && trace[i].actual==observed@[i],
        trace.last().post==old(pool).count,old(vs)@.contains(trace.last().end),
    ensures linked(p,final(pool)),owns(final(pool),root),
        final(pool).free==old(pool).free,final(pool).credit.resource()==old(pool).credit.resource(),
        final(pool).seen==old(pool).seen,final(vs)@.contains(trace[0].start),
        match out {
            None=>final(pool).n==old(pool).n && final(pool).count==old(pool).count,
            Some(new)=>trace.last().actual==old(pool).n &&
                final(pool).n==old(pool).n+1 && owns(final(pool),&new@),
        },
{
    let mut i=0usize;
    while i<observed.len()
        invariant i<=observed.len(),trace.len()==observed.len(),
            super::retry::losses(trace,0,trace.len()-1),
            forall|j:int| 0<=j<trace.len() ==> #[trigger] trace[j].order==observe_order() &&
                0<trace[j].expected<usize::MAX && trace[j].actual==observed@[j],
            i<trace.len() ==> previous==trace[i as int].expected,
            i>0 ==> previous==trace[i-1].actual,
        decreases observed.len()-i,
    {
        previous=super::miss(previous,observed[i],Ghost(trace[i as int]));
        i+=1;
    }
    proof {
        super::retry::bounded(trace,0,trace.len()-1);
        let last=trace.last();
        let t=last.op.load_timestamp;
        assert(pool.count.hist().contains_timestamp(t));
        assert(pool.base<=t<=pool.last);
        assert(previous==pool.count.hist().get(t).unwrap().0);
        assert(previous>0);
        ThreadView::contains_trans(vs@,last.end,trace[0].start);
    }
    let result=retain(p,Tracked(pool),Tracked(root),Tracked(&mut *vs),previous);
    proof {ThreadView::contains_trans(vs@,old(vs)@,trace[0].start);}
    result
}

// The surviving original handle is the sole owner at the boundary.
// Consume any new credit first, then retire the original allocation.
fn finish_retry<T>(p:*mut Allocation<T>,Tracked(pool):Tracked<Pool<T>>,
    Tracked(root):Tracked<Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,
    previous:usize,observed:Vec<usize>,Ghost(trace):Ghost<Seq<super::retry::Attempt<usize>>>)
    ->(out:T)
    requires linked(p,&pool),owns(&pool,&root),pool.n==1,trace.len()==observed.len(),
        super::retry::losses(trace,0,trace.len()-1),previous==trace[0].expected,
        forall|i:int| 0<=i<trace.len() ==> #[trigger] trace[i].order==observe_order() &&
            0<trace[i].expected<usize::MAX && trace[i].actual==observed@[i],
        trace.last().post==pool.count,old(vs)@.contains(trace.last().end),
    ensures out==pool.credit.resource().value().value,final(vs)@.contains(trace[0].start),
        forall|v:ThreadView| #[trigger] pool.seen.contains(v) ==> final(vs)@.contains(v),
{
    let tracked mut live=pool;
    let fresh=resume(p,Tracked(&mut live),Tracked(&root),Tracked(&mut *vs),previous,observed,Ghost(trace));
    if let Some(extra)=fresh {
        let ghost cloned=vs@;
        let Tracked(after)=release(p,Tracked(live),extra,Tracked(&mut *vs),|_ignored:T| ()).unwrap_err();
        proof {
            ThreadView::contains_trans(vs@,cloned,trace[0].start);
            live=after;
        }
    }
    assert(live.n==1);
    assert(live.credit.resource()==pool.credit.resource());
    assert(pool.seen.subset_of(live.seen));
    let ghost ready=vs@;
    let result=release(p,Tracked(live),Tracked(root),Tracked(&mut *vs),|v:T|->(x:T) ensures x==v, {v});
    proof {ThreadView::contains_trans(vs@,ready,trace[0].start);}
    assert(result.is_ok());
    assert(result.unwrap()==pool.credit.resource().value().value);
    assert forall|v:ThreadView| #[trigger] pool.seen.contains(v) implies vs@.contains(v) by {assert(live.seen.contains(v));}
    result.unwrap()
}
}
}
include!("strong_retry.rs");
