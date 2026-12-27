// Resolve a detached callback using the same ticket-indexed book
// as the temporal close client. Never inspect the opposite-side book.
verus! {
spec fn remaining<W>(rights:WakeRights<W>,slot:Option<(u128,PPtr<W>)>)->WakeRights<W> {
    match slot {Some((id,_))=>rights.remove(id),None=>rights}
}
spec fn delivered_value<W>(rights:WakeRights<W>,slot:Option<(u128,PPtr<W>)>)->Option<W> {
    match slot {Some((id,_))=>value_of(right_at(rights,id)),None=>None}
}

fn take_callback<W>(Ghost(before):Ghost<Slots<W>>,Ghost(after):Ghost<Slots<W>>,
    Tracked(rights):Tracked<&mut WakeRights<W>>,slot:Option<(u128,PPtr<W>)>)
    ->(out:Option<W>)
    requires witnesses(before,*old(rights)),removal(before,after,slot),
    ensures witnesses(after,*final(rights)),*final(rights)==remaining(*old(rights),slot),
        out==delivered_value(*old(rights),slot),out.is_some()==slot.is_some(),
{
    let tracked own=forward_right(before,after,rights,slot);
    let entry=match slot {Some((_,ptr))=>Some(ptr),None=>None};
    resolve_observer(entry,Tracked(own))
}

#[verifier::prophetic]
spec fn dispatched<W,R,A:Fn(W)->R>(rights:WakeRights<W>,slot:Option<(u128,PPtr<W>)>,
    receipt:Option<R>,action:A)->bool {
    match slot {
        Some((k,_))=>rights.contains_key(k) && receipt.is_some()
            && action.ensures((rights[k].value(),),receipt.unwrap()),
        None=>receipt.is_none(),
    }
}

// A selected writer can release two different registrations under
// the same lock. The waiting maps may even use identical numeric keys.
fn transmit<T,W,R,A:Fn(W)->R>(fifo:&mut VecDeque<PPtr<T>>,limit:usize,
    readers:&mut BTreeMap<u128,PPtr<W>>,writers:&mut BTreeMap<u128,PPtr<W>>,
    Tracked(rr):Tracked<&mut WakeRights<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,value:PPtr<T>,Tracked(item):Tracked<PointsTo<T>>,
    Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,older:usize,reserved:usize,left:u32,action:A,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(W,u32,Ghost<Option<(u128,PPtr<W>)>>,Ghost<Option<(u128,PPtr<W>)>>,Option<R>,Option<R>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        witnesses(old(readers)@,*old(rr)),witnesses(old(writers)@,*old(wr)),
        matches_fifo(old(fifo)@,*old(rights)),item.is_init(),item.pptr()==value,
        forall|observer:W| #[trigger] action.requires((observer,)),
        old(fifo)@.len()<=limit,old(ticket).is_some(),w.contains(old(ticket).unwrap()),
        live_ok(old(writers)@,old(writers)@.dom().union(w),*old(next)),
        overdue.subset_of(old(writers)@.dom().union(w)),reserved==overdue.len(),left>0,
        older==reserved_before(overdue,old(ticket).unwrap()).len(),
        old(fifo)@.len()+older<limit,
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        witnesses(final(readers)@,*final(rr)),witnesses(final(writers)@,*final(wr)),
        matches_fifo(final(fifo)@,*final(rights)),*final(rights)==old(rights).push(item),
        final(fifo)@==old(fifo)@.push(value),out.0==wake,out.1+1==left,
        final(ticket).is_none(),*final(next)==*old(next),
        super::minimum_claim(old(readers)@,final(readers)@,out.2@),
        super::claim_if(old(writers)@,final(writers)@,out.3@,final(fifo)@.len()<limit),
        *final(rr)==remaining(*old(rr),out.2@),*final(wr)==remaining(*old(wr),out.3@),
        dispatched(*old(wr),out.3@,out.4,action),dispatched(*old(rr),out.2@,out.5,action),
{
    let ghost before_r=readers@;
    let ghost before_w=writers@;
    let (fresh,Tracked(fresh_right))=PPtr::new(wake);
    let (_,unused,reader,writer,balance,_)=owned_push(fifo,limit,readers,writers,next,ticket,
        fresh,value,Tracked(item),Tracked(&mut *rights),older,reserved,left,
        Ghost(overdue),Ghost(r),Ghost(w));
    let ghost chosen_r=reader;
    let ghost chosen_w=writer;
    assert(removal(before_r,readers@,reader));
    assert(removal(before_w,writers@,writer));
    let unused=unused.unwrap().into_inner(Tracked(fresh_right));
    let one=take_callback(Ghost(before_w),Ghost(writers@),Tracked(&mut *wr),writer);
    let two=take_callback(Ghost(before_r),Ghost(readers@),Tracked(&mut *rr),reader);
    let (sent,received)=super::wake_pair::deliver(one,two,action);
    proof {
        if let Some((k,_))=chosen_w {assert(old(wr).contains_key(k));}
        if let Some((k,_))=chosen_r {assert(old(rr).contains_key(k));}
    }
    (unused,balance,Ghost(chosen_r),Ghost(chosen_w),sent,received)
}

// The future owns its input even when its registered observer has
// already been selected. Resolve the other side of that race using
// the pre-cancel permission book before invoking either callback.
fn cancel_registered<T,W,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    writers:&mut BTreeMap<u128,PPtr<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    next:u128,ticket:&mut Option<u128>,used:usize,limit:usize,
    input:&mut Option<PPtr<T>>,Tracked(own):Tracked<PointsTo<T>>,reserved_after:usize,
    run:R,dispose:D,Ghost(live):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>,Ghost<Option<(u128,PPtr<W>)>>,Ghost<Set<u128>>))
    requires btree_map_wf(old(writers)),witnesses(old(writers)@,*old(wr)),
        old(ticket).is_some(),used<=limit,
        pending_map(old(writers)@,live,next,*old(ticket),overdue,true,used,limit),
        own.is_init(),*old(input)==Some(own.pptr()),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures btree_map_wf(final(writers)),witnesses(final(writers)@,*final(wr)),
        final(ticket).is_none(),final(input).is_none(),
        out.3@==overdue.remove(old(ticket).unwrap()),
        pending_map(final(writers)@,live.remove(old(ticket).unwrap()),next,None,out.3@,true,used,limit),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        run.ensures((Withdrawal::Discard(Some(own.value())),),out.1@.last()),
        ({
            let id=old(ticket).unwrap();
            if old(wr).contains_key(id) {
                &&& out.2@.is_none() && out.1@.len()==2
                &&& *final(wr)==old(wr).remove(id)
                &&& run.ensures((Withdrawal::Retire(old(wr)[id].value()),),out.1@[0])
            } else {
                &&& super::claim_if(old(writers)@,final(writers)@,out.2@,used<limit)
                &&& *final(wr)==remaining(*old(wr),out.2@)
                &&& match out.2@ {
                    Some((k,_))=>old(wr).contains_key(k) && out.1@.len()==2
                        && run.ensures((Withdrawal::Wake(old(wr)[k].value()),),out.1@[0]),
                    None=>out.1@.len()==1,
                }
            }
        }),
{
    let ghost before=writers@;
    let ghost prior=*ticket;
    let (old_wake,forward,_,rest)=withdraw_live(writers,next,ticket,true,used,limit,
        reserved_after,0,Ghost(live),Ghost(overdue));
    proof {
        if !before.contains_key(prior.unwrap()) {
            assert(before.remove(prior.unwrap()) =~= before);
            assert(removal(before,writers@,forward));
            if let Some((k,_))=forward {assert(old(wr).contains_key(k));}
        }
        assert(before.contains_key(prior.unwrap())==old(wr).contains_key(prior.unwrap()));
        assert(watch_change(before,writers@,prior,None,old_wake,forward));
    }
    let ghost chosen=forward;
    let (retire,wake)=apply_change(Ghost(before),Ghost(writers@),Tracked(&mut *wr),
        Ghost(prior),Ghost(None),Tracked(None),old_wake,forward);
    proof {
        if before.contains_key(prior.unwrap()) {
            assert(!wr.contains_key(prior.unwrap()));
            assert(*wr =~= old(wr).remove(prior.unwrap()));
        }
    }
    let mut value=Some(input.take().unwrap().into_inner(Tracked(own)));
    let (saved,log)=withdraw_input(retire,wake,&mut value,run,dispose);
    (saved,log,Ghost(chosen),rest)
}
}
