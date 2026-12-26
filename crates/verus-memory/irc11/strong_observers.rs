// Instantiate retirement service for every nonempty contiguous observer
// set. Release peers first, keep a loan on the reentrant observer, then
// finish its callback after a separate finite delay.
include!("strong_churn.rs");
verus! {
spec fn observers(n:nat)->Set<nat>
    decreases n,
{
    if n==0 {Set::empty()} else {observers((n-1) as nat).insert((n-1) as nat)}
}
proof fn member(n:nat,i:nat)
    ensures observers(n).contains(i) == (i<n),
    decreases n,
{
    if n>0 {member((n-1) as nat,i);}
}
spec fn observer_order(n:nat,delay:nat,wait:nat)->Suffix {
    Suffix {
        state:|i:nat|Remaining{
            live:if i<n {observers((n-i) as nat)}
                else if i<=n+delay+1 {set![0nat]} else {Set::empty()},
            loans:if i<=n+delay {set![(0nat,0nat)]} else {Set::empty()},
            freed:i>n+delay+wait+2,
        },
        action:|i:nat|if i+1<n {Change::Release((n-i-1) as nat)}
            else if i==n+delay {Change::End(0,0)}
            else if i==n+delay+1 {Change::Release(0)}
            else if i==n+delay+wait+2 {Change::Finish}
            else {Change::Idle},
    }
}
proof fn ordered(n:nat,delay:nat,wait:nat)
    requires n>0,
    ensures service(observer_order(n,delay,wait)),(observer_order(n,delay,wait).state)(0).live==observers(n),
{
    let r=observer_order(n,delay,wait);
    assert(observers(1) =~= set![0nat]) by {reveal_with_fuel(observers,2);}
    assert forall|i:nat| #[trigger] step(r,i) by {
        let a=(r.state)(i);
        let b=(r.state)(i+1);
        if i<n {member((n-i) as nat,0);}
        if i+1<n {
            let j=(n-i-1) as nat;
            member(j,j);
            assert(a.live==observers(j).insert(j));
            assert(b.live =~= a.live.remove(j));
        }
        if i==n+delay {assert(b.loans =~= a.loans.remove((0nat,0nat)));}
        if i==n+delay+1 {assert(b.live =~= a.live.remove(0nat));}
    }
    assert forall|i:nat| #[trigger] fair(r,i) by {
        let x=(r.state)(i);
        assert((r.action)(n+delay)==Change::End(0,0));
        assert((r.action)(n+delay+wait+2)==Change::Finish);
        if i<n {member((n-i) as nat,0);}
        assert forall|h:nat| #[trigger] x.live.contains(h) && clean(x,h) implies
            exists|j:nat|j>=i && #[trigger] (r.action)(j)==Change::Release(h) by {
            if h==0 {
                assert(!x.loans.contains((0nat,0nat)));
                assert((r.action)(n+delay+1)==Change::Release(0));
            } else {
                assert(i<n);
                member((n-i) as nat,h);
                assert((r.action)((n-h-1) as nat)==Change::Release(h));
            }
        }
    }
}
}
