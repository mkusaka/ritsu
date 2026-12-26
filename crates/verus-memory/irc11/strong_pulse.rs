// Repeat a direct retain and fast debit without acquiring the anchor.
// A lost fast probe stops the sequence with both credits still live.
// Their release may only resume once the gate has been returned.
include!("strong_fork.rs");
verus! {
spec fn bounded_suffix<T>(pool:&Pool<T>,prior:nat)->bool {
    &&& prior<=pool.last
    &&& forall|t:nat| prior<=t<=pool.last ==>
        2<=(#[trigger] pool.count.hist().get(t)).unwrap().0<=3
}

proof fn advance<T>(before:&Pool<T>,after:&Pool<T>,prior:nat,p:*mut Allocation<T>)
    requires bounded_suffix(before,prior),linked(p,after),2<=after.n<=3,
        before.last<=after.last<=before.last+1,
        forall|t:nat| t<=before.last ==> #[trigger] after.count.hist().get(t)==before.count.hist().get(t),
    ensures bounded_suffix(after,prior),
{
    assert forall|t:nat| prior<=t<=after.last implies
        2<=(#[trigger] after.count.hist().get(t)).unwrap().0<=3 by {
        if t>before.last {assert(t==after.last);}
    }
}

type Flight<T>=(Tracked<Pool<Slot<T>>>,Tracked<Pool<T>>,
    Option<(Tracked<Share<Slot<T>>>,Tracked<Share<T>>,bool)>);

fn pulse<T>(a:*mut Allocation<Slot<T>>,p:*mut Allocation<T>,
    Tracked(roots):Tracked<Pool<Slot<T>>>,Tracked(root):Tracked<&Share<Slot<T>>>,
    Tracked(payload):Tracked<Pool<T>>,Tracked(active):Tracked<&Share<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(prior):Ghost<nat>,rounds:usize,budgets:(usize,usize))
    ->(out:Flight<T>)
    requires linked(a,&roots),owns(&roots,root),linked(p,&payload),owns(&payload,active),
        bounded_suffix(&payload,prior),payload.n==2,roots.n>=2,
    ensures linked(a,&out.0@),linked(p,&out.1@),bounded_suffix(&out.1@,prior),
        final(vs)@.contains(old(vs)@),
        out.0@.credit.id()==roots.credit.id(),out.0@.credit.resource()==roots.credit.resource(),
        out.0@.free==roots.free,roots.seen.subset_of(out.0@.seen),
        out.1@.credit.id()==payload.credit.id(),out.1@.credit.resource()==payload.credit.resource(),
        out.1@.free==payload.free,payload.seen.subset_of(out.1@.seen),
        match out.2 {
            None=>out.0@.n==roots.n && out.1@.n==2,
            Some((r,h,_))=>out.0@.n==roots.n+1 && out.1@.n==3 && owns(&out.0@,&r@) && owns(&out.1@,&h@),
        },
    decreases rounds,
{
    let tracked mut current=roots;
    let tracked mut live=payload;
    let source=Some(p);
    let ghost reserved;
    let (anchor,owner)=upgrade_pair!(source,stored,verus_exec_expr!({
        let Some(next)=try_clone(a,Tracked(&mut current),Tracked(root),Tracked(&mut *vs),budgets.0)
            else {return (Tracked(current),Tracked(live),None);};
        proof {reserved=vs@;}
        next
    }),verus_exec_expr!({
        try_clone(*stored,Tracked(&mut live),Tracked(active),Tracked(&mut *vs),budgets.1)
    })).unwrap();
    proof {
        ThreadView::contains_trans(vs@,reserved,old(vs)@);
        advance(&payload,&live,prior,p);
    }
    let retained=owner.is_some();
    if let Some(h)=owner {
        if rounds==0 {return (Tracked(current),Tracked(live),Some((anchor,h,false)));}
        let ghost cloned=live;
        let ghost observed=vs@;
        let result=try_shared_release(p,Tracked(&mut live),h,Tracked(&mut *vs));
        proof {
            ThreadView::contains_trans(vs@,observed,old(vs)@);
            advance(&cloned,&live,prior,p);
        }
        if let Err(pending)=result {return (Tracked(current),Tracked(live),Some((anchor,pending,true)));}
    }
    let ghost debited=vs@;
    let rest=release(a,Tracked(current),anchor,Tracked(&mut *vs),|_unused:Slot<T>| ()).unwrap_err();
    assert(rest@.n==roots.n);
    proof {ThreadView::contains_trans(vs@,debited,old(vs)@);}
    if !retained {return (rest,Tracked(live),None);}
    let ghost resume=vs@;
    let tail=pulse(a,p,rest,Tracked(root),Tracked(live),Tracked(active),Tracked(&mut *vs),Ghost(prior),rounds-1,budgets);
    proof {
        ThreadView::contains_trans(vs@,resume,old(vs)@);
        assert(roots.seen.subset_of(tail.0@.seen));
        assert(payload.seen.subset_of(tail.1@.seen));
    }
    tail
}
}
