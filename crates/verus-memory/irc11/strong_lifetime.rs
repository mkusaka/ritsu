// One initialized allocation, one long-lived loan and an arbitrary
// sequence of retain attempts and releases of sibling owners.
include!("strong_create.rs");
verus! {
spec fn held_label<T>(rights:Map<usize,(Share<T>,usize)>,j:usize)->bool {
    exists|k:usize| #[trigger] rights.dom().contains(k) && rights[k].1==j
}

proof fn accounting<T>(old_rights:Map<usize,(Share<T>,usize)>,rights:Map<usize,(Share<T>,usize)>,
    old_issued:Set<usize>,issued:Set<usize>,old_published:Set<usize>,published:Set<usize>,count:usize)
    requires
        forall|j:usize| #[trigger] old_issued.contains(j) ==> old_published.contains(j) || held_label(old_rights,j),
        forall|j:usize| #[trigger] old_published.contains(j) ==> published.contains(j),
        forall|k:usize| #[trigger] old_rights.dom().contains(k) ==>
            published.contains(old_rights[k].1) || (rights.dom().contains(k) && rights[k].1==old_rights[k].1),
        forall|j:usize| #[trigger] issued.contains(j) ==> old_issued.contains(j) ||
            (rights.dom().contains((count-1) as usize) && rights[(count-1) as usize].1==j),
    ensures forall|j:usize| #[trigger] issued.contains(j) ==> published.contains(j) || held_label(rights,j),
{
        assert forall|j:usize| #[trigger] issued.contains(j) implies published.contains(j) ||
                held_label(rights,j) by {
            if !published.contains(j) {
                if old_issued.contains(j) {
                    assert(!old_published.contains(j));
                    let k=choose|k:usize| #[trigger] old_rights.dom().contains(k) && old_rights[k].1==j;
                    assert(rights.dom().contains(k) && rights[k].1==j);
                } else {
                    let k=(count-1) as usize;
                    assert(rights.dom().contains(k) && rights[k].1==j);
                }
            }
        }
}

fn lifecycle<T,R,F:FnOnce(T)->R>(v:T,trace:Vec<bool>,Tracked(remote):Tracked<Map<usize,ViewSeen>>,
    Ghost(delay):Ghost<nat>,Ghost(wait):Ghost<nat>,finish:F)
    ->(out:(R,Tracked<ViewSeen>,Ghost<Set<usize>>))
    requires size_of::<Allocation<T>>()>0,finish.requires((v,)),
        forall|j:usize|j<trace.len() ==> #[trigger] remote.dom().contains(j),
    ensures finish.ensures((v,),out.0),
        forall|j:usize| #[trigger] out.2@.contains(j) ==> j<trace.len() && trace@[j as int]
            && out.1@@.contains(remote[j]@),
{
    let (p,Tracked(mut s),Tracked(owner),Tracked(mut view))=create(v);
    proof {owner.agree(&s.credit);}
    let loan=ptr_ref(p as *const Allocation<T>,Tracked(owner.borrow()));
    let ghost allocation=s.free;
    let tracked mut rights=Map::<usize,(Share<T>,usize)>::tracked_empty();
    let ghost mut issued=Set::<usize>::empty();
    let ghost mut published=Set::<usize>::empty();
    let mut count=1usize;
    let mut i=0usize;
    while i<trace.len() || count>1
        invariant i<=trace.len(),count>0,linked(p,&s),owns(&s,&owner),
            forall|j:usize|j<trace.len() ==> #[trigger] remote.dom().contains(j),
            s.n==count,s.free==allocation,s.credit.resource()==owner.resource(),
            s.credit.resource().value().value==v,*loan==s.credit.resource().value(),
            forall|j:usize| #[trigger] issued.contains(j) ==> published.contains(j) ||
                held_label(rights,j),
            forall|j:usize| #[trigger] published.contains(j) ==> j<i && trace@[j as int]
                && s.seen.contains(remote[j]@),
            forall|k:usize| #[trigger] rights.dom().contains(k)==(1<=k<count),
            forall|k:usize| #[trigger] rights.dom().contains(k) ==> owns(&s,&rights[k].0)
                && rights[k].1<i && trace@[rights[k].1 as int],
        decreases trace.len()-i,count,
    {
        let ghost old_rights=rights;
        let ghost old_published=published;
        let ghost old_issued=issued;
        let want=if i<trace.len() {
            let decision=trace[i];
            i+=1;
            decision
        } else {false};
        if want {
            let (seen,_,_)=loan.owners.load(OBSERVE,Tracked(&mut view),Tracked(&s.count));
            let result=retain(p,Tracked(&mut s),Tracked(&owner),Tracked(&mut view),seen);
            if let Some(h)=result {
                let Tracked(new)=h;
                proof {
                    let tracked label=(i-1) as usize;
                    rights.tracked_insert(count,(new,label));
                    assert(rights.dom().contains(count) && rights[count].1==label);
                    issued=issued.insert(label);
                }
                count+=1;
            }
        } else if count>1 {
            count-=1;
            assert(rights.dom().contains(count));
            assert(owns(&s,&rights[count].0));
            let tracked (other,label)=rights.tracked_remove(count);
            let tracked mut vs=*remote.tracked_borrow(label);
            let Tracked(rest)=release(p,Tracked(s),Tracked(other),Tracked(&mut vs),|_unused:T| ()).unwrap_err();
            proof {
                s=rest;
                published=published.insert(label);
            }
        }
        proof {accounting(old_rights,rights,old_issued,issued,old_published,published,count);}
    }
    let current=use_ref(&loan.value);
    assert(*current==v);
    let tracked mut owned=Map::<nat,Share<T>>::tracked_empty();
    let tracked mut views=Map::<nat,ViewSeen>::tracked_empty();
    let ghost r=plan(false,delay,wait);
    proof {
        owned.tracked_insert(0nat,owner);
        views.tracked_insert(0nat,view);
        scheduled(false,delay,wait);
        assert(owned.dom() =~= (r.state)(0).live);
        assert(owned.dom() =~= views.dom());
    }
    let (result,Tracked(last))=drain(p,Tracked(s),Tracked(owned),Tracked(views),count,Ghost(r),finish);
    assert(rights.dom() =~= Set::empty());
    assert forall|j:usize| #[trigger] issued.contains(j) implies j<trace.len() && trace@[j as int]
        && last@.contains(remote[j]@) by {assert(published.contains(j));assert(s.seen.contains(remote[j]@));}
    (result,Tracked(last),Ghost(issued))
}
}
