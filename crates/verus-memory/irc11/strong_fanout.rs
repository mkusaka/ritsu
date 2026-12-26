// Repeated downgrades from the original active owner. Only successful
// retains create retirement obligations. Preserve the exact shares.
include!("strong_observers.rs");
verus! {
type Observers<T>=(Tracked<Map<nat,Share<Slot<T>>>>,Tracked<Map<nat,ViewSeen>>,usize);
fn fanout<T>(a:*mut Allocation<Slot<T>>,Tracked(roots):Tracked<&mut Pool<Slot<T>>>,
    Tracked(root):Tracked<&Share<Slot<T>>>,Tracked(first):Tracked<Share<Slot<T>>>,
    Tracked(vs):Tracked<&mut ViewSeen>,limit:usize,budget:usize)->(out:Observers<T>)
    requires linked(a,old(roots)),owns(old(roots),root),owns(old(roots),&first),old(roots).n==2,
    ensures linked(a,final(roots)),owns(final(roots),root),final(roots).n==out.2+1,
        final(roots).credit.resource()==old(roots).credit.resource(),
        final(roots).seen==old(roots).seen,final(roots).free==old(roots).free,
        final(vs)@.contains(old(vs)@),0<out.2<=limit+1,
        out.0@.dom()==observers(out.2 as nat),out.1@.dom()==out.0@.dom(),
        out.0@.dom().len()==out.2,out.0@[0nat]==first,
        forall|i:nat| #[trigger] out.0@.dom().contains(i) ==> owns(final(roots),&out.0@[i]),
{
    let tracked mut rights=Map::<nat,Share<Slot<T>>>::tracked_empty();
    let tracked mut views=Map::<nat,ViewSeen>::tracked_empty();
    proof {
        rights.tracked_insert(0,first);
        views.tracked_insert(0,*vs);
        ThreadView::contains_refl(vs@);
        assert(rights.dom() =~= observers(1)) by {reveal_with_fuel(observers,2);}
        assert(views.dom() =~= rights.dom());
    }
    let mut count=1usize;
    let mut left=limit;
    while left>0
        invariant
            linked(a,roots),owns(roots,root),roots.n==count+1,
            roots.credit.resource()==old(roots).credit.resource(),
            roots.seen==old(roots).seen,roots.free==old(roots).free,
            vs@.contains(old(vs)@),0<count,count+left<=limit+1,
            rights.dom()==observers(count as nat),rights.dom()==views.dom(),
            rights.dom().len()==count,rights[0nat]==first,
            forall|i:nat| #[trigger] rights.dom().contains(i) ==> owns(roots,&rights[i]),
        decreases left,
    {
        let ghost prior=vs@;
        let candidate=try_clone(a,Tracked(&mut *roots),Tracked(root),Tracked(&mut *vs),budget);
        proof {ThreadView::contains_trans(vs@,prior,old(vs)@);}
        if let Some(token)=candidate {
            let Tracked(h)=token;
            proof {
                let i=count as nat;
                member(i,i);
                rights.tracked_insert(i,h);
                views.tracked_insert(i,*vs);
                assert(rights.dom() =~= observers(i+1));
                assert(views.dom() =~= rights.dom());
            }
            count+=1;
        }
        left-=1;
    }
    (Tracked(rights),Tracked(views),count)
}
}
