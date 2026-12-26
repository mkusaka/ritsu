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
