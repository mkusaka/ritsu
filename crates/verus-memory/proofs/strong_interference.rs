// SC counterpart of the failed-observation replay. Generate each
// failed CAS from an actual interfering retain or debit on this same
// allocation. No external sequence of winning observations is supplied.
include!("strong_borrow.rs");
include!("../src/commit.rs");

verus! {
#[verifier::loop_isolation(false)]
fn contended<T>(value:T,steps:Vec<bool>)->(out:T)
    requires size_of::<Allocation<T>>()>0,steps.len()+2<=usize::MAX,
    ensures out==value,
{
    let (p,Tracked(mut s),Tracked(root))=first(value);
    proof {root.agree(&s.credit);}
    let loan=independent(p,Tracked(&root));
    let header=ptr_ref(p as *const Allocation<T>,Tracked(root.borrow()));
    let mut previous=header.owners.load(Tracked(&s.count));
    let tracked mut peers=Map::<usize,Share<T>>::tracked_empty();
    let mut count=1usize;
    let mut i=0usize;
    let fresh=loop
        invariant i<=steps.len(),steps.len()+2<=usize::MAX,
            linked(p,&s),owns(&s,&root),*loan==value,s.credit.resource().value().value==value,
            1<=count<=i+1,previous==count,count==s.count.value(),
            forall|k:usize| #[trigger] peers.dom().contains(k)==(1<=k<count),
            forall|k:usize| #[trigger] peers.dom().contains(k) ==> owns(&s,&peers[k]),
        decreases steps.len()-i+1,
    {
        if i<steps.len() {
            if steps[i] || count==1 {
                let other=clone_share(p,Tracked(&mut s),Tracked(&root),count).unwrap().unwrap();
                let Tracked(h)=other;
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
        }
        let attempt=clone_share(p,Tracked(&mut s),Tracked(&root),previous);
        if let Some(copy)=refresh_word!(previous,attempt) {
            assert(copy.is_some());
            break copy.unwrap();
        }
        assert(previous==count);
    };
    let Tracked(mut rest)=release_share(p,Tracked(s),fresh,|_ignored:T| ()).unwrap_err();
    while count>1
        invariant linked(p,&rest),owns(&rest,&root),count==rest.count.value(),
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
    release_share(p,Tracked(rest),Tracked(root),|v:T|->(x:T) ensures x==v, {v}).unwrap()
}
}
