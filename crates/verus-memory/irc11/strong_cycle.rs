// Both physical allocations originate here. One actual weak observer
// supplies the reentrant denial check and survives until final service.
include!("strong_churn.rs");
verus! {
fn cycle<T>(value:T,attempts:usize,Ghost(delay):Ghost<nat>,Ghost(wait):Ghost<nat>)->(out:T)
    requires size_of::<Allocation<T>>()>0,size_of::<Allocation<Slot<T>>>()>0,
    ensures out==value,
{
    let x=match initialize(value) {
        Ok(x)=>x,
        Err(v)=>return v,
    };
    let Initial{anchor,lock,gate,roots,root,payload,active,view}=x;
    let Tracked(mut current)=roots;
    let Tracked(mut caller)=view;
    let Some(weak)=try_clone(anchor,Tracked(&mut current),Tracked(root.borrow()),Tracked(&mut caller)) else {
        proof {ThreadView::contains_trans(caller@,x.view@@,published(&gate@));}
        let x=Initial{anchor,lock,gate,roots:Tracked(current),root,payload,active,view:Tracked(caller)};
        return finish_owner(x,Ghost(value));
    };
    let Tracked(observer)=weak;
    let Tracked(mut gate)=gate;
    let (Tracked(current),payload,_)=churn(anchor,&lock,Tracked(&mut gate),Tracked(current),
        Tracked(&observer),payload,Tracked(&mut caller),attempts);
    let tracked mut rights=Map::<nat,Share<Slot<T>>>::tracked_empty();
    let tracked mut views=Map::<nat,ViewSeen>::tracked_empty();
    proof {
        rights.tracked_insert(0,observer);
        views.tracked_insert(0,caller);
        scheduled(false,delay,wait);
        assert(rights.dom() =~= set![0nat]);
        assert(views.dom() =~= set![0nat]);
    }
    let (result,_,_)=retire(anchor,lock,Tracked(gate),Tracked(current),root,payload,active,
        Tracked(caller),Tracked(rights),Tracked(views),1,Ghost(plan(false,delay,wait)),Ghost(0nat));
    result
}
}
