// Both physical allocations originate here. One actual weak observer
// supplies the reentrant denial check and survives until final service.
include!("strong_fork.rs");
verus! {
fn cycle<T>(value:T,attempts:usize,contenders:usize,extra:usize,Ghost(delay):Ghost<nat>,Ghost(wait):Ghost<nat>)->(out:T)
    requires size_of::<Allocation<T>>()>0,size_of::<Allocation<Slot<T>>>()>0,
    ensures out==value,
{
    let x=match initialize(value) {
        Ok(x)=>x,
        Err(v)=>return v,
    };
    let Initial{owner,anchor,lock,gate,roots,root,payload,active,view}=x;
    let Tracked(mut current)=roots;
    let Tracked(mut caller)=view;
    let Some(weak)=try_clone(anchor,Tracked(&mut current),Tracked(root.borrow()),Tracked(&mut caller)) else {
        proof {ThreadView::contains_trans(caller@,x.view@@,published(&gate@));}
        let x=Initial{owner,anchor,lock,gate,roots:Tracked(current),root,payload,active,view:Tracked(caller)};
        return finish_owner(x,Ghost(value));
    };
    let Tracked(observer)=weak;
    let Tracked(mut gate)=gate;
    let (Tracked(mut current),payload,_)=churn(anchor,&lock,Tracked(&mut gate),Tracked(current),
        Tracked(&observer),payload,Tracked(&mut caller),attempts,contenders);
    let (Tracked(mut current),payload)=fork(anchor,owner,&lock,Tracked(&mut gate),Tracked(current),
        Tracked(root.borrow()),payload,Tracked(active.borrow()),Tracked(&mut caller));
    let (rights,views,count)=fanout(anchor,Tracked(&mut current),Tracked(root.borrow()),
        Tracked(observer),Tracked(&mut caller),extra);
    proof {
        ordered(count as nat,delay,wait);
        member(count as nat,0);
    }
    let (result,_,_)=retire(owner,anchor,lock,Tracked(gate),Tracked(current),root,payload,active,
        Tracked(caller),rights,views,count,Ghost(observer_order(count as nat,delay,wait)),Ghost(0nat));
    result
}
}
