// An owner with no surviving weak observers can retire the anchor
// immediately. This includes an unsuccessful first downgrade.
include!("strong_initialize.rs");
verus! {
fn finish_owner<T>(x:Initial<T>,Ghost(value):Ghost<T>)->(out:T)
    requires initialized(x,value),
    ensures out==value,
{
    let Initial{owner,anchor,lock,gate,roots,root,payload,active,view}=x;
    let Tracked(mut gate)=gate;
    let Tracked(mut view)=view;
    let Tracked(mut live)=payload;
    let credit=last_probe(owner,Tracked(&mut live),active,Tracked(&mut view));
    let (p,rest,last)=clear(owner,anchor,&lock,Tracked(&mut gate),Tracked(roots.borrow()),Tracked(root.borrow()),
        Tracked(live),credit,Tracked(&mut view));
    let result=release(p,rest,last,Tracked(&mut view),|v:T|->(x:T) ensures x==v, {v}).unwrap();
    let ghost cell=roots@.credit.resource().value().value;
    release(anchor,roots,root,Tracked(&mut view),move |s:Slot<T>| requires s==cell, {
        let permission=finish_gate::<T>(lock,Tracked(gate));
        let retired=s.into_inner(permission);
        assert(retired.is_none());
    }).unwrap();
    result
}
}
