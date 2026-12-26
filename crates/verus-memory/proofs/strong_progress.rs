include!("strong_borrow.rs");
include!("support/retirement.rs");

verus! {
// One fractional share per remaining owner. The ghost schedule chooses
// the order of releases and permits outstanding loans on other owners.
// No polling or ghost bookkeeping is present in production Drop.
fn drain<T,R,F:FnOnce(T)->R>(p:*mut Allocation<T>,Tracked(s):Tracked<Pool<T>>,
    Tracked(rights):Tracked<Map<nat,Share<T>>>,Ghost(r):Ghost<Suffix>,finish:F)->(out:R)
    requires linked(p,&s),service(r),
        rights.dom()==(r.state)(0).live,rights.dom().len()==s.count.value(),
        forall|h:nat| #[trigger] rights.dom().contains(h) ==> owns(&s,&rights[h]),
        finish.requires((s.credit.resource().value().value,)),
    ensures finish.ensures((s.credit.resource().value().value,),out),
{
    let tracked mut s=s;
    let tracked mut rights=rights;
    let ghost value=s.credit.resource().value().value;
    let ghost allocation=s.free;
    let ghost (k,f)=terminal(r);
    let ghost mut i=0nat;
    let mut count=ptr_ref(p as *const Allocation<T>,Tracked(s.credit.borrow()))
        .owners.load(Tracked(&s.count));
    while count>1
        invariant service(r),i<=k,k<f,(r.action)(k) is Release,
            (r.state)(k).live.len()==1,(r.state)(k).loans.is_empty(),
            linked(p,&s),s.free==allocation,s.credit.resource().value().value==value,
            count==s.count.value(),rights.dom()==(r.state)(i).live,rights.dom().len()==count,
            forall|h:nat| #[trigger] rights.dom().contains(h) ==> owns(&s,&rights[h]),
        decreases count,
    {
        let ghost (at,h)=next_release(r,i,k);
        assert(at<k && clean((r.state)(at),h));
        let tracked right=rights.tracked_remove(h);
        let Tracked(rest)=release_share(p,Tracked(s),Tracked(right),|_:T| ()).unwrap_err();
        proof {
            s=rest;
            i=at+1;
        }
        count-=1;
    }
    let ghost (at,h)=next_release(r,i,k);
    proof {
        if at<k {
            prefix(r,at+1,k);
            assert((r.state)(at+1).live.is_empty());
            assert((r.state)(k).live.is_empty());
            assert(false);
        }
        assert(at==k && clean((r.state)(k),h));
        assert((r.action)(f)==Change::Finish);
    }
    let tracked last=rights.tracked_remove(h);
    release_share(p,Tracked(s),Tracked(last),finish).unwrap()
}
}
