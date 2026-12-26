// Both physical allocations originate here. One actual weak observer
// supplies the reentrant denial check and survives until final service.
include!("strong_takeover.rs");
verus! {
fn cycle<T>(value:T,attempts:usize,contenders:usize,extra:usize,rounds:usize,budgets:(usize,usize),Ghost(delay):Ghost<nat>,Ghost(wait):Ghost<nat>)->(out:T)
    requires size_of::<Allocation<T>>()>0,size_of::<Allocation<Slot<T>>>()>0,
    ensures out==value,
{
    let x=match initialize(value,budgets.1) {
        Ok(x)=>x,
        Err(v)=>return v,
    };
    let Initial{owner,anchor,lock,gate,roots,root,payload,active,view}=x;
    let Tracked(mut current)=roots;
    let Tracked(mut caller)=view;
    let Some(weak)=try_clone(anchor,Tracked(&mut current),Tracked(root.borrow()),Tracked(&mut caller),budgets.0) else {
        proof {ThreadView::contains_trans(caller@,x.view@@,published(&gate@));}
        let x=Initial{owner,anchor,lock,gate,roots:Tracked(current),root,payload,active,view:Tracked(caller)};
        return finish_owner(x,Ghost(value));
    };
    let Tracked(observer)=weak;
    let Tracked(mut gate)=gate;
    let (Tracked(mut current),payload,_)=churn(anchor,&lock,Tracked(&mut gate),Tracked(current),
        Tracked(&observer),payload,Tracked(&mut caller),attempts,contenders,budgets);
    let (Tracked(mut current),payload)=fork(anchor,owner,&lock,Tracked(&mut gate),Tracked(current),
        Tracked(root.borrow()),payload,Tracked(active.borrow()),Tracked(&mut caller),budgets);
    let (rights,Tracked(mut views),count)=fanout(anchor,Tracked(&mut current),Tracked(root.borrow()),
        Tracked(observer),Tracked(&mut caller),extra,budgets.0);
    proof {
        ordered(count as nat,delay,wait);
        member(count as nat,0);
    }
    let ghost origin=caller@;
    let tracked mut observer_view=views.tracked_remove(0nat);
    let (Tracked(current),root,payload,active,Tracked(caller))=takeover(anchor,owner,&lock,
        Tracked(&mut gate),Tracked(current),root,payload,active,Tracked(caller),
        Tracked(rights.borrow().tracked_borrow(0nat)),Tracked(&mut observer_view),rounds,budgets);
    proof {views.tracked_insert(0nat,observer_view);assert(views.dom() =~= rights@.dom());}
    let (result,Tracked(last),_)=retire(owner,anchor,lock,Tracked(gate),Tracked(current),root,payload,active,
        Tracked(caller),rights,Tracked(views),count,Ghost(observer_order(count as nat,delay,wait)),Ghost(0nat));
    proof {
        if !caller@.contains(origin) {
            let prior=choose|v:ThreadView| #[trigger] current.seen.contains(v) && v.contains(origin);
            ThreadView::contains_trans(last@,prior,origin);
        } else {ThreadView::contains_trans(last@,caller@,origin);}
        assert(last@.contains(origin));
    }
    result
}
}
