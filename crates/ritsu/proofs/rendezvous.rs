include!("wait_queue.rs");
#[path = "../src/channel/rendezvous_steps.rs"]
mod rendezvous_steps;
use rendezvous_steps::{accept, deposit};
use vstd::simple_pptr::PPtr;

verus! {
spec fn head<W>(queue:Map<u128,W>, id:u128, observer:W)->bool {
    queue.contains_key(id) && queue[id]==observer
        && forall|j:u128| #[trigger] queue.contains_key(j) ==> id<=j
}
}

verus! {
fn offer_lifetime<T>(value:T,closed:bool)->(out:T)
    ensures out==value,
{
    let (p,Tracked(owned))=PPtr::new(value);
    let mut writers=BTreeMap::new();
    let mut offers=BTreeMap::new();
    let mut next=0u128;
    assert(fresh(writers@,next));
    let key=book(&mut writers,&mut next,());
    deposit(&mut offers,key,p);
    let recovered=if closed {
        let batch=detach(&mut writers);
        assert(batch@.contains_key(key));
        withdraw(&mut offers,key).unwrap()
    } else {
        assert(writers@.dom() =~= offers@.dom());
        let pair=accept(&mut writers,&mut offers);
        assert(!Map::<u128,()>::empty().contains_key(key));
        assert(pair.is_some());
        let ghost id=choose|id:u128|head(Map::<u128,()>::empty().insert(key,()),id,pair.unwrap().0)
            && writers@==#[trigger] Map::<u128,()>::empty().insert(key,()).remove(id)
            && pair.unwrap().1==Map::<u128,PPtr<T>>::empty().insert(key,p)[id]
            && offers@==Map::<u128,PPtr<T>>::empty().insert(key,p).remove(id);
        assert(id==key);
        pair.unwrap().1
    };
    let again=withdraw(&mut offers,key);
    assert(again.is_none());
    recovered.into_inner(Tracked(owned))
}
}

verus! {
// The offer remains owned by its sender until the receiving turn
// extracts it. Closure detaches observers but leaves all unmatched
// values in the offer map. A ticket can still report success after close.
fn acknowledge<T,W>(writers:&mut BTreeMap<u128,W>,offers:&mut BTreeMap<u128,T>,
    ticket:&mut Option<u128>,wake:W,closed:bool,exhausted:bool)
    ->(out:(Option<Result<(),T>>,Option<W>,bool))
    requires btree_map_wf(old(writers)),btree_map_wf(old(offers)),old(ticket).is_some(),
        if closed {old(writers)@.is_empty()} else {old(writers)@.dom()==old(offers)@.dom()},
    ensures btree_map_wf(final(writers)),btree_map_wf(final(offers)),
        final(ticket).is_none()==out.0.is_some(),
        ({
            let id=old(ticket).unwrap();
            let accepted=!old(offers)@.contains_key(id);
            &&& out.2==(exhausted && (accepted || closed))
            &&& out.0.is_some()==(!exhausted && (accepted || closed))
            &&& out.0.is_none() ==> *final(ticket)==*old(ticket)
            &&& if accepted || closed {
                &&& final(writers)@==old(writers)@ && out.1==Some(wake)
                &&& if exhausted {
                    final(offers)@==old(offers)@
                } else if accepted {
                    out.0==Some(Ok::<(),T>(())) && final(offers)@==old(offers)@
                } else {
                    out.0==Some(Err::<(),T>(old(offers)@[id]))
                        && final(offers)@==old(offers)@.remove(id)
                }
            } else {
                &&& final(writers)@==old(writers)@.insert(id,wake)
                &&& out.1==Some(old(writers)@[id]) && final(offers)@==old(offers)@
            }
        }),
{
    let id=ticket.unwrap();
    let accepted=!offers.contains_key(&id);
    if accepted || closed {
        if exhausted {return (None,Some(wake),true);}
    }
    if accepted {
        *ticket=None;
        return (Some(Ok(())),Some(wake),false);
    }
    if closed {
        *ticket=None;
        let value=withdraw(offers,id).unwrap();
        return (Some(Err(value)),Some(wake),false);
    }
    assert(writers@.dom().contains(id));
    let prior=match refresh(writers,id,wake) {
        Ok(old_waker)=>old_waker,
        Err(unused)=>{assert(false);unused},
    };
    (None,Some(prior),false)
}

// Exercise both possible owners with the same linear allocation. The
// delivery may have committed just before closing detached the writers.
fn deferred_owner<T>(value:T,matched:bool)->(out:T)
    ensures out==value,
{
    let (p,Tracked(owned))=PPtr::new(value);
    let mut writers=BTreeMap::new();
    let mut offers=BTreeMap::new();
    let mut next=0u128;
    assert(fresh(writers@,next));
    let key=book(&mut writers,&mut next,());
    let mut ticket=Some(key);
    deposit(&mut offers,key,p);
    let delivered=if matched {
        assert(writers@.dom() =~= offers@.dom());
        let pair=accept(&mut writers,&mut offers);
        assert(!Map::<u128,()>::empty().contains_key(key));
        assert(pair.is_some());
        let ghost id=choose|id:u128| head(Map::<u128,()>::empty().insert(key,()),id,pair.unwrap().0)
            && writers@==#[trigger] Map::<u128,()>::empty().insert(key,()).remove(id)
            && pair.unwrap().1==Map::<u128,PPtr<T>>::empty().insert(key,p)[id]
            && offers@==Map::<u128,PPtr<T>>::empty().insert(key,p).remove(id);
        assert(id==key);
        Some(pair.unwrap().1)
    } else {None};
    let _=detach(&mut writers);
    let (first,_,deferred)=acknowledge(&mut writers,&mut offers,&mut ticket,(),true,true);
    assert(deferred && first.is_none() && ticket==Some(key));
    let (second,_,_)=acknowledge(&mut writers,&mut offers,&mut ticket,(),true,false);
    assert(ticket.is_none() && !offers@.contains_key(key));
    let outcome=second.unwrap();
    let recovered=match outcome {
        Ok(())=>delivered.unwrap(),
        Err(v)=>{assert(delivered.is_none());v},
    };
    recovered.into_inner(Tracked(owned))
}
}
