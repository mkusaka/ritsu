// Construct a two-pool weak-capable owner. A conservative lost initial
// retain returns the input through physical destruction of the first
// allocation. Success protects the saved credit before any downgrade.
include!("strong_retire.rs");
verus! {
struct Initial<T> {
    owner:*mut Allocation<T>,
    anchor:*mut Allocation<Slot<T>>,
    lock:AtomicUsize,
    gate:Tracked<Gate<T>>,
    roots:Tracked<Pool<Slot<T>>>,
    root:Tracked<Share<Slot<T>>>,
    payload:Tracked<Pool<T>>,
    active:Tracked<Share<T>>,
    view:Tracked<ViewSeen>,
}
spec fn initialized<T>(x:Initial<T>,value:T)->bool {
    &&& linked(x.anchor,&x.roots@) && owns(&x.roots@,&x.root@) && x.roots@.n==1
    &&& ready(&x.lock,&x.gate@,&x.roots@)
    &&& anchor_link(&x.payload@,&x.gate@.snapshot)
    &&& x.gate@.snapshot.value().unwrap().0==x.owner
    &&& owns(&x.payload@,&x.active@) && x.payload@.n==2
    &&& x.payload@.credit.resource().value().value==value
    &&& x.view@@.contains(published(&x.gate@))
}
fn initialize<T>(value:T,budget:usize)->(out:Result<Initial<T>,T>)
    requires size_of::<Allocation<T>>()>0,size_of::<Allocation<Slot<T>>>()>0,
    ensures match out {Ok(x)=>initialized(x,value),Err(v)=>v==value},
{
    let (p,Tracked(mut payload),active,Tracked(mut view))=create(value);
    let Some(saved)=try_clone(p,Tracked(&mut payload),Tracked(active.borrow()),Tracked(&mut view),budget) else {
        let x=release(p,Tracked(payload),active,Tracked(&mut view),|v:T|->(x:T) ensures x==v, {v}).unwrap();
        return Err(x);
    };
    let ((anchor,roots,root,Tracked(other)),permit)=anchor_start!(
        (p,saved),entry,PCell::new(entry),protected,(create(protected.0),protected.1),
    );
    assert(permit@.value().is_some());
    let tracked combined=view.join(other);
    let (lock,gate,view)=gate::<T>(permit,Tracked(combined));
    proof {ThreadView::contains_refl(view@@);}
    Ok(Initial{owner:p,anchor,lock,gate,roots,root,payload:Tracked(payload),active,view})
}
}
