// SC counterpart of the failed-observation replay. Generate each
// failed CAS from an actual interfering retain or debit on this same
// allocation. No external sequence of winning observations is supplied.
include!("strong_borrow.rs");

// Each pair selects retain/debit and whether to attempt the caller's
// CAS after the operation. Deferring the attempt allows whole batches,
// including 1 -> 2 -> 1 and other count ABA cycles. At exhaustion the
// caller always attempts, then gets a quiet retry if it lost.
verus! {
#[verifier::loop_isolation(false)]
fn contended<T>(value:T,steps:Vec<(bool,bool)>)->(out:T)
    requires size_of::<Allocation<T>>()>0,steps.len()+2<=usize::MAX,
    ensures out==value,
{
    let (p,Tracked(mut s),initial)=first(value);
    let root=Counted{ptr:owner_pointer!(new p),ownership:initial};
    proof {root.ownership.borrow().agree(&s.credit);}
    let loan=independent(p,Tracked(root.ownership.borrow()));
    let header=wrap_owner(p).allocation(Tracked(root.ownership.borrow().borrow()));
    let mut previous=header.owners.load(Tracked(&s.count));
    let tracked mut peers=Map::<usize,Share<T>>::tracked_empty();
    let mut count=1usize;
    let mut i=0usize;
    let fresh=loop
        invariant i<=steps.len(),steps.len()+2<=usize::MAX,
            root.ptr.as_ptr()==p,linked(p,&s),owns(&s,&root.ownership@),*loan==value,s.credit.resource().value().value==value,
            1<=count<=i+1,1<=previous<=i+1,count==s.count.value(),
            i==steps.len() ==> previous==count,
            forall|k:usize| #[trigger] peers.dom().contains(k)==(1<=k<count),
            forall|k:usize| #[trigger] peers.dom().contains(k) ==> owns(&s,&peers[k]),
        decreases steps.len()-i+1,
    {
        if i<steps.len() {
            let (retain,attempt_now)=steps[i];
            if retain || count==1 {
                let other=counted_clone(&root,Tracked(&mut s),count).unwrap().unwrap();
                assert(other.ptr.as_ptr()==p);
                let Tracked(h)=other.ownership;
                proof {peers.tracked_insert(count,h);}
                count+=1;
            } else {
                count-=1;
                assert(peers.dom().contains(count));
                assert(owns(&s,&peers[count]));
                let tracked h=peers.tracked_remove(count);
                let Tracked(rest)=release_share(p,Tracked(s),Tracked(h),|_ignored:T| ()).unwrap_err();
                proof {s=rest;}
            }
            i+=1;
            if !attempt_now && i<steps.len() {continue;}
        }
        let attempt=counted_clone(&root,Tracked(&mut s),previous);
        assert((previous==count)==attempt.is_ok());
        if let Some(copy)=refresh_word!(previous,attempt) {
            assert(copy.is_some());
            break copy.unwrap();
        }
        assert(previous==count);
    };
    let Tracked(mut rest)=release_share(owner_pointer!(raw fresh.ptr),Tracked(s),fresh.ownership,|_ignored:T| ()).unwrap_err();
    while count>1
        invariant root.ptr.as_ptr()==p,linked(p,&rest),owns(&rest,&root.ownership@),count==rest.count.value(),
            rest.credit.resource().value().value==value,*loan==value,
            forall|k:usize| #[trigger] peers.dom().contains(k)==(1<=k<count),
            forall|k:usize| #[trigger] peers.dom().contains(k) ==> owns(&rest,&peers[k]),
        decreases count,
    {
        count-=1;
        assert(peers.dom().contains(count));
        assert(owns(&rest,&peers[count]));
        let tracked h=peers.tracked_remove(count);
        let Tracked(next)=release_share(p,Tracked(rest),Tracked(h),|_ignored:T| ()).unwrap_err();
        proof {rest=next;}
    }
    let still_live=use_ref(loan);
    assert(*still_live==value);
    release_share(p,Tracked(rest),root.ownership,|v:T|->(x:T) ensures x==v, {v}).unwrap()
}
}

verus! {
// A real 1 -> 2 -> 1 batch permits the stale retain to succeed. Its new
// credit is minted from the live owner, never from the released peer.
fn count_aba<T>(value:T)->(out:T)
    requires size_of::<Allocation<T>>()>0,
    ensures out==value,
{
    let (p,Tracked(mut s),initial)=first(value);
    let root=Counted{ptr:owner_pointer!(new p),ownership:initial};
    proof {root.ownership.borrow().agree(&s.credit);}
    let loan=independent(p,Tracked(root.ownership.borrow()));
    let header=wrap_owner(p).allocation(Tracked(root.ownership.borrow().borrow()));
    let seen=header.owners.load(Tracked(&s.count));
    let peer=counted_clone(&root,Tracked(&mut s),seen).unwrap().unwrap();
    let Tracked(mut back)=release_share(owner_pointer!(raw peer.ptr),Tracked(s),peer.ownership,|_ignored:T| ()).unwrap_err();
    let resumed=counted_clone(&root,Tracked(&mut back),seen);
    assert(resumed.is_ok());
    let fresh=resumed.unwrap().unwrap();
    let live=use_ref(loan);
    assert(*live==value);
    let Tracked(last)=release_share(p,Tracked(back),root.ownership,|_ignored:T| ()).unwrap_err();
    release_share(owner_pointer!(raw fresh.ptr),Tracked(last),fresh.ownership,|v:T|->(x:T) ensures x==v, {v}).unwrap()
}
}
