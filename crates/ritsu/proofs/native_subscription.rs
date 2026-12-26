// One native listener lifetime. The loop projection supplies the successful
// enrollment and the later would-block attempt. The event queue also has
// a peer, so both inline and overflow storage are possible.
include!("inline_event.rs");

verus! {
pub fn settle(after_poll:bool,peer:bool,subscribed:usize,rechecked:usize)
    requires subscribed<rechecked,
{
    let mut head=None;
    let mut tail=BTreeMap::<u128,Option<usize>>::new();
    let mut next=0u128;
    if peer {
        let _=subscribe_event(&mut head,&mut tail,&mut next,None);
    }
    let mut ticket=subscribe_event(&mut head,&mut tail,&mut next,None);
    let original=ticket;
    if after_poll {
        let prior=refresh_event(&mut head,&mut tail,&mut ticket,Some(subscribed));
        assert(prior==Ok::<Option<usize>,Option<usize>>(None));
    }
    let skip=empty_event(&head,&tail); assert(!skip);
    let (batch,rest)=detach_event(&mut head,&mut tail);
    assert(members(batch,rest@).contains_key(original));
    if after_poll {
        // This batch owns the callback. Actually invoking it needs service.
        assert(members(batch,rest@)[original]==Some(subscribed));
    }
    // Reuse before the first poll or repoll cannot swallow the notification.
    let fresh_id=subscribe_event(&mut head,&mut tail,&mut next,None);
    let out=refresh_event(&mut head,&mut tail,&mut ticket,Some(rechecked));
    assert(out==Err::<Option<usize>,Option<usize>>(Some(rechecked)));
    assert(members(head,tail@).contains_key(fresh_id));
}
}

// Arbitrary serialization of concurrent operations under the event mutex.
// A callback is labeled by the unique step at which it was registered.
verus! {
#[derive(Copy,Clone)]
enum Edit {
    Enroll,
    Poll(u128),
    Cancel(u128),
    Notify,
    NotifyAll,
}

fn history(mut head:Head<Option<usize>>,mut tail:Tail<Option<usize>>,mut next:u128,
    edits:Vec<Edit>)->(out:(Option<Option<usize>>,Option<usize>))
    requires btree_map_wf(&tail), fifo(head,tail@), fresh(members(head,tail@),next),
        next+edits.len()+1<=u128::MAX,
    ensures out.0.is_some() ==> out.0.unwrap()==out.1,
{
    let key=subscribe_event(&mut head,&mut tail,&mut next,None);
    let mut latest=None;
    let mut captured=None;
    let mut i=0;
    while i<edits.len()
        invariant i<=edits.len(), next+edits.len()-i<=u128::MAX, key<next,
            fifo(head,tail@),btree_map_wf(&tail),fresh(members(head,tail@),next),
            if captured.is_none() {
                members(head,tail@).contains_key(key) && members(head,tail@)[key]==latest
            } else {
                !members(head,tail@).contains_key(key) && captured==Some(latest)
            },
        decreases edits.len()-i,
    {
        match edits[i] {
            Edit::Enroll=>{
                let _=subscribe_event(&mut head,&mut tail,&mut next,None);
            }
            Edit::Poll(id)=>{
                if id<next {
                    let mut ticket=id;
                    let result=refresh_event(&mut head,&mut tail,&mut ticket,Some(i));
                    if id==key {
                        if captured.is_none() {
                            assert(result==Ok::<Option<usize>,Option<usize>>(latest));
                            latest=Some(i);
                        } else {
                            assert(result==Err::<Option<usize>,Option<usize>>(Some(i)));
                        }
                    }
                }
            }
            Edit::Cancel(id)=>{
                let prior=cancel_event(&mut head,&mut tail,id);
                if id==key && prior.is_some() {captured=prior;}
            }
            Edit::Notify=>{
                if let Some((id,value))=select_event(&mut head,&mut tail) {
                    if id==key {captured=Some(value);}
                }
            }
            Edit::NotifyAll=>{
                let (batch,rest)=detach_event(&mut head,&mut tail);
                if captured.is_none() {
                    let mut h=batch;
                    let mut t=rest;
                    captured=cancel_event(&mut h,&mut t,key);
                    if cfg!(lost_batch_control) {captured=None;}
                }
            }
        }
        i+=1;
    }
    let mut ticket=key;
    let result=refresh_event(&mut head,&mut tail,&mut ticket,Some(i));
    assert(result.is_err()==captured.is_some());
    (captured,latest)
}
}
