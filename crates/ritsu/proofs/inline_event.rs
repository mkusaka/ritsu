include!("listener.rs");
#[path = "../src/primitives/inline_event_steps.rs"]
mod inline_event_steps;
use inline_event_steps::*;

verus! {
spec fn members<W>(head:Head<W>,tail:Map<u128,W>)->Map<u128,W> {
    match head { Some((k,w))=>tail.insert(k,w), None=>tail }
}
spec fn fifo<W>(head:Head<W>,tail:Map<u128,W>)->bool {
    head.is_some() ==> forall|j:u128| #[trigger] tail.contains_key(j) ==> head.unwrap().0<j
}
}

verus! {
// Track three separately allocated callbacks across inline replacement,
// cancellation vs selection, detach, and stale withdrawal after reuse.
fn observer_ownership<T>(a:T,b:T,c:T,drop_first:bool)->(out:(T,T,T))
    ensures out==(a,b,c),
{
    let (first,Tracked(pa))=PPtr::new(a);
    let (replacement,Tracked(pb))=PPtr::new(b);
    let (second,Tracked(pc))=PPtr::new(c);
    let mut head=None;
    let mut tail=BTreeMap::<u128,PPtr<T>>::new();
    let mut next=0u128;
    assert(fresh(members(head,tail@),next));
    let mut id=subscribe_event(&mut head,&mut tail,&mut next,first);
    let key=subscribe_event(&mut head,&mut tail,&mut next,second);
    let previous=match refresh_event(&mut head,&mut tail,&mut id,replacement) {
        Ok(w)=>w,Err(w)=>{assert(false);w}
    };
    let prior=previous.into_inner(Tracked(pa));
    let removed=if drop_first {
        cancel_event(&mut head,&mut tail,id).unwrap()
    } else {
        let (selected,slot)=select_event(&mut head,&mut tail).unwrap();
        assert(selected==id);
        slot
    };
    assert(members(head,tail@) =~= Map::<u128,PPtr<T>>::empty().insert(key,second));
    let (mut h,mut t)=detach_event(&mut head,&mut tail);
    assert(members(h,t@).contains_key(key));
    let (other,w)=select_event(&mut h,&mut t).unwrap();
    assert(other==key);
    assert(fresh(members(head,tail@),next));
    let reentry=subscribe_event(&mut head,&mut tail,&mut next,w);
    let stale=cancel_event(&mut head,&mut tail,key);
    assert(stale.is_none());
    let last=cancel_event(&mut head,&mut tail,reentry).unwrap();
    (prior,removed.into_inner(Tracked(pb)),last.into_inner(Tracked(pc)))
}
}

#[path = "../src/primitives/empty_event.rs"]
mod empty_event;
use empty_event::empty_event;
