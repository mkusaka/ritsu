// Arbitrary finite mutex histories at queue linearization points. A
// client map represents all pending Lock futures, including reservations
// selected but not yet polled. The protected value has one linear right.
include!("mutex.rs");

verus! {
enum Command<T,W> {
    Try,
    Poll(Option<u128>,W),
    Cancel(u128),
    Replace(T),
    Unlock,
}

spec fn placed<T>(slot:Option<PPtr<T>>,guard:Option<PPtr<T>>,pointer:PPtr<T>)->bool {
    (slot==Some(pointer) && guard.is_none()) ||
    (slot.is_none() && guard==Some(pointer))
}

// Operations are popped from the tail. Invalid commands stutter. A
// replacement can change the protected value only while a guard owns it.
fn history<T,W>(initial_value:T,mut commands:Vec<Command<T,W>>)->(out:(Vec<T>,T))
    ensures if out.0@.len()==0 {out.1==initial_value} else {out.0@[0]==initial_value},
{
    let (pointer,Tracked(mut right))=PPtr::new(initial_value);
    let mut slot=Some(pointer);
    let mut guard=None;
    let mut reserved=false;
    let mut next=0u128;
    let mut q=BTreeMap::<u128,W>::new();
    let mut futures=BTreeMap::<u128,()>::new();
    let mut retired=Vec::<T>::new();
    let ghost mut accepted=seq![initial_value];
    proof {
        initial(q@);
        assert(futures@.dom() =~= Set::<u128>::empty());
    }
    while commands.len()>0
        invariant
            btree_map_wf(&q),btree_map_wf(&futures),
            valid(q@,futures@.dom(),next,slot.is_some(),reserved),
            placed(slot,guard,pointer),
            right.pptr()==pointer,right.is_init(),
            accepted==retired@+seq![right.value()],
            accepted.len()>0,accepted[0]==initial_value,
        decreases commands.len(),
    {
        match commands.pop().unwrap() {
            Command::Try=>{
                let out=try_acquire::<PPtr<T>,W>(&mut slot,reserved,next,Ghost(q@),Ghost(futures@.dom()));
                if let Some(value)=out {
                    assert(guard.is_none());
                    guard=Some(value);
                }
            }
            Command::Poll(prior,observer)=>{
                let active=match prior {
                    None=>true,
                    Some(id)=>futures.contains_key(&id),
                };
                if active && next<u128::MAX {
                    let ghost live=futures@.dom();
                    let mut ticket=prior;
                    let (value,_)=observe(&mut slot,&mut reserved,&mut q,&mut next,&mut ticket,
                        observer,Ghost(live));
                    if let Some(id)=prior {
                        let _=withdraw(&mut futures,id).unwrap();
                    }
                    if let Some(id)=ticket {
                        let _=futures.insert(id,());
                    }
                    assert(futures@.dom() =~= rights(live,prior,ticket));
                    if let Some(value)=value {
                        assert(guard.is_none());
                        guard=Some(value);
                    }
                }
            }
            Command::Cancel(id)=>{
                if futures.contains_key(&id) {
                    let ghost live=futures@.dom();
                    let mut ticket=Some(id);
                    let _=drop_future(&mut q,&mut reserved,&mut ticket,slot.is_some(),next,Ghost(live));
                    let _=withdraw(&mut futures,id).unwrap();
                    assert(futures@.dom() =~= live.remove(id));
                }
            }
            Command::Replace(value)=>{
                if let Some(p)=guard {
                    let old=p.replace(Tracked(&mut right),value);
                    retired.push(old);
                    proof {
                        accepted=accepted.push(value);
                        assert(accepted =~= retired@+seq![right.value()]);
                    }
                }
            }
            Command::Unlock=>{
                if guard.is_some() {
                    let _=return_owned_guard(&mut slot,&mut guard,&mut q,&mut reserved,next,
                        Ghost(futures@.dom()));
                }
            }
        }
    }
    // Return the remaining guard and drop all outstanding futures. This
    // may repeatedly transfer a reservation through selected cancellations.
    if guard.is_some() {
        let _=return_owned_guard(&mut slot,&mut guard,&mut q,&mut reserved,next,Ghost(futures@.dom()));
    }
    loop
        invariant btree_map_wf(&q),btree_map_wf(&futures),
            valid(q@,futures@.dom(),next,true,reserved),
        decreases futures@.dom().len(),
    {
        let ghost live=futures@.dom();
        match first(&futures) {
            Some(id)=>{
                let mut ticket=Some(id);
                let _=drop_future(&mut q,&mut reserved,&mut ticket,true,next,Ghost(live));
                let _=withdraw(&mut futures,id).unwrap();
                assert(futures@.dom() =~= live.remove(id));
            }
            None=>{
                assert(!reserved && q@.is_empty());
                break;
            }
        }
    }
    let value=slot.unwrap().into_inner(Tracked(right));
    assert(accepted==retired@+seq![value]);
    (retired,value)
}
}
