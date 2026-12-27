// One initialized allocation, one long-lived loan and an arbitrary
// sequence of retain attempts and releases of sibling owners.
include!("strong_create.rs");
include!("../proofs/support/clone_prefix.rs");
verus! {
struct Handle<T> {
    ptr:*mut Allocation<T>,
    ownership:Tracked<Share<T>>,
}

impl<T> Handle<T> {
    fn allocation(&self)->(out:&Allocation<T>)
        requires self.ptr.addr()!=0,self.ownership@.resource().ptr()==self.ptr,self.ownership@.resource().is_init(),
        ensures *out==self.ownership@.resource().value(),
    {
        wrap_owner(self.ptr).allocation(Tracked(self.ownership.borrow()))
    }

    fn loan(&self)->(out:&T)
        requires self.ptr.addr()!=0,self.ownership@.resource().ptr()==self.ptr,self.ownership@.resource().is_init(),
        ensures *out==self.ownership@.resource().value().value,
    {
        owner_value!(self,[])
    }
}

spec fn held_label<T>(rights:Seq<(Handle<T>,usize)>,j:usize)->bool {
    exists|k:int| 0<=k<rights.len() && (#[trigger] rights[k]).1==j
}

proof fn accounting<T>(old_rights:Seq<(Handle<T>,usize)>,rights:Seq<(Handle<T>,usize)>,
    old_issued:Set<usize>,issued:Set<usize>,old_published:Set<usize>,published:Set<usize>,count:usize)
    requires
        forall|j:usize| #[trigger] old_issued.contains(j) ==> old_published.contains(j) || held_label(old_rights,j),
        forall|j:usize| #[trigger] old_published.contains(j) ==> published.contains(j),
        forall|k:int| 0<=k<old_rights.len() ==>
            published.contains((#[trigger] old_rights[k]).1) || (k<rights.len() && rights[k].1==old_rights[k].1),
        forall|j:usize| #[trigger] issued.contains(j) ==> old_issued.contains(j) ||
            (count>=2 && count-2<rights.len() && rights[count-2].1==j),
    ensures forall|j:usize| #[trigger] issued.contains(j) ==> published.contains(j) || held_label(rights,j),
{
        assert forall|j:usize| #[trigger] issued.contains(j) implies published.contains(j) ||
                held_label(rights,j) by {
            if !published.contains(j) {
                if old_issued.contains(j) {
                    assert(!old_published.contains(j));
                    let k=choose|k:int| 0<=k<old_rights.len() && (#[trigger] old_rights[k]).1==j;
                    assert(k<rights.len() && rights[k].1==j);
                } else {
                    let k=count-2;
                    assert(k<rights.len() && rights[k].1==j);
                }
            }
        }
}

fn lifecycle<T,R,F:FnOnce(T)->R>(v:T,trace:Vec<bool>,budget:usize,Tracked(remote):Tracked<Map<usize,ViewSeen>>,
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
    let root=Handle{ptr:p,ownership:Tracked(owner)};
    let loan=root.loan();
    let ghost allocation=s.free;
    let mut rights=Vec::<(Handle<T>,usize)>::new();
    let ghost mut issued=Set::<usize>::empty();
    let ghost mut published=Set::<usize>::empty();
    let mut count=1usize;
    let mut i=0usize;
    while i<trace.len() || count>1
        invariant i<=trace.len(),count>0,linked(p,&s),owns(&s,&root.ownership@),
            forall|j:usize|j<trace.len() ==> #[trigger] remote.dom().contains(j),
            s.n==count,s.free==allocation,s.credit.resource()==root.ownership@.resource(),
            s.credit.resource().value().value==v,*loan==v,root.ptr==p,
            forall|j:usize| #[trigger] issued.contains(j) ==> published.contains(j) ||
                held_label(rights@,j),
            forall|j:usize| #[trigger] published.contains(j) ==> j<i && trace@[j as int]
                && s.seen.contains(remote[j]@),
            rights.len()+1==count,
            forall|k:int| 0<=k<rights.len() ==> (#[trigger] rights@[k]).0.ptr==p
                && owns(&s,&rights@[k].0.ownership@) && rights@[k].1<i && trace@[rights@[k].1 as int],
        decreases trace.len()-i,count,
    {
        let ghost old_rights=rights@;
        let ghost old_published=published;
        let ghost old_issued=issued;
        let want=if i<trace.len() {
            let decision=trace[i];
            i+=1;
            decision
        } else {false};
        if want {
            let result=clone_prefix(root.ptr,Tracked(&mut s),Tracked(root.ownership.borrow()),Tracked(&mut view),budget);
            if let Ok(Some(h))=result {
                let peer=cloned_owner!(Handle,root,h);
                assert(peer.ptr==p);
                let label=i-1;
                rights.push((peer,label));
                proof {issued=issued.insert(label);}
                count+=1;
            }
        } else if count>1 {
            count-=1;
            let (peer,label)=rights.pop().unwrap();
            assert(peer.ptr==p);
            assert(owns(&s,&peer.ownership@));
            let tracked mut vs=*remote.tracked_borrow(label);
            let Tracked(rest)=release(peer.ptr,Tracked(s),peer.ownership,Tracked(&mut vs),|_unused:T| ()).unwrap_err();
            proof {
                s=rest;
                published=published.insert(label);
            }
        }
        proof {accounting(old_rights,rights@,old_issued,issued,old_published,published,count);}
    }
    let current=use_ref(loan);
    assert(*current==v);
    let Tracked(owner)=root.ownership;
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
    assert(rights.len()==0);
    assert forall|j:usize| #[trigger] issued.contains(j) implies j<trace.len() && trace@[j as int]
        && last@.contains(remote[j]@) by {assert(published.contains(j));assert(s.seen.contains(remote[j]@));}
    (result,Tracked(last),Ghost(issued))
}
}

verus! {
// A long-lived root is unnecessary. Move each fresh handle into the
// previous owner's place. The successor's loan remains live across
// retirement of its predecessor. At exhaustion keep the current owner.
fn successor<T>(value:T,budgets:Vec<usize>,Tracked(remote):Tracked<Map<usize,ViewSeen>>)
    ->(out:(T,Tracked<ViewSeen>,usize))
    requires size_of::<Allocation<T>>()>0,
        forall|j:usize| j<budgets.len() ==> #[trigger] remote.dom().contains(j),
    ensures out.0==value,out.2<=budgets.len(),
        forall|j:usize| j<out.2 ==> out.1@@.contains(#[trigger] remote[j]@),
{
    let (p,Tracked(mut s),credit,Tracked(mut view))=create(value);
    let mut owner=Handle{ptr:p,ownership:credit};
    let ghost allocation=s.free;
    let mut i=0usize;
    while i<budgets.len()
        invariant i<=budgets.len(),linked(p,&s),s.n==1,s.free==allocation,
            owner.ptr==p,owns(&s,&owner.ownership@),s.credit.resource().value().value==value,
            forall|j:usize| j<budgets.len() ==> #[trigger] remote.dom().contains(j),
            forall|j:usize| j<i ==> s.seen.contains(#[trigger] remote[j]@),
        decreases budgets.len()-i,
    {
        let trial=clone_prefix(owner.ptr,Tracked(&mut s),Tracked(owner.ownership.borrow()),
            Tracked(&mut view),budgets[i]);
        let Ok(Some(new))=trial else {break;};
        let next=cloned_owner!(Handle,owner,new);
        proof {next.ownership.borrow().agree(&s.credit);}
        let live=next.loan();
        let tracked mut prior=*remote.tracked_borrow(i);
        let Tracked(rest)=release(owner.ptr,Tracked(s),owner.ownership,Tracked(&mut prior),|_v:T| ()).unwrap_err();
        let current=use_ref(live);
        assert(*current==value);
        assert(rest.seen.contains(remote[i]@));
        owner=next;
        proof {s=rest;}
        i+=1;
    }
    let result=release(owner.ptr,Tracked(s),owner.ownership,Tracked(&mut view),
        |v:T|->(x:T) ensures x==v, {v}).unwrap();
    assert forall|j:usize| j<i implies view@.contains(#[trigger] remote[j]@) by {
        assert(s.seen.contains(remote[j]@));
    }
    (result,Tracked(view),i)
}
}
