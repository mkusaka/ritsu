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

// The registration and handoff share a lock but have separate ownership
// moves. A stale retry may deposit its new observer and take an older one.
fn poll_registered<W>(waiting:&mut BTreeMap<u128,PPtr<W>>,Tracked(book):Tracked<&mut WakeRights<W>>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,available:usize,closed:bool,
    reserved:usize,older:usize,left:u32,
    Ghost(live):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>,Ghost(writer):Ghost<bool>)
    ->(out:(u32,bool,bool,Option<W>,Option<W>,Ghost<Option<(u128,PPtr<W>)>>,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),live_ok(old(waiting)@,live,*old(next)),
        witnesses(old(waiting)@,*old(book)),
        overdue.subset_of(live),reserved==overdue.len(),
        covers(old(waiting)@.dom(),live.difference(old(waiting)@.dom()),demand(writer,available as nat)),
        old(ticket).is_none() ==> *old(next)<u128::MAX,
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap())
            && older==reserved_before(overdue,old(ticket).unwrap()).len(),
    ensures btree_map_wf(final(waiting)),witnesses(final(waiting)@,*final(book)),
        out.1==(left==0 && entitled(old(waiting)@,*old(ticket),available,closed,overdue)),
        out.2==(left>0 && entitled(old(waiting)@,*old(ticket),available,closed,overdue)),
        out.0+(if out.2 {1int} else {0int})==left,
        old(ticket).is_some() && !old(waiting)@.contains_key(old(ticket).unwrap())
            && !out.1 && !out.2 ==> ({
                let id=old(ticket).unwrap();
                &&& *final(ticket)==Some(id)
                &&& out.5@.is_some()==(available>0 && super::earlier(old(waiting)@.dom(),id))
                &&& out.6@==overdue.insert(id)
            }),
        out.4==delivered_value(*old(book),out.5@),
        out.4.is_some()==out.5@.is_some(),
        ({
            let now=add_ticket(remove_ticket(live,*old(ticket)),*final(ticket));
            &&& live_ok(final(waiting)@,now,*final(next))
            &&& out.6@.subset_of(now)
            &&& !out.2 ==> covers(final(waiting)@.dom(),now.difference(final(waiting)@.dom()),
                demand(writer,available as nat))
        }),
        if out.1 || out.2 {
            &&& out.3==Some(wake) && out.5@.is_none()
            &&& *final(book)==*old(book) && final(waiting)@==old(waiting)@
            &&& *final(ticket)==if out.1 {*old(ticket)} else {None}
        } else {
            let id=final(ticket).unwrap();
            &&& final(ticket).is_some() && final(book).contains_key(id)
            &&& final(book)[id].value()==wake
            &&& out.3==value_of(right_at(*old(book),id))
            &&& out.5@.is_some() ==> out.5@.unwrap().0<id && out.3.is_none()
            &&& final(book).remove(id)==remaining(*old(book),out.5@).remove(id)
        },
{
    let ghost before=waiting@;
    let (ptr,Tracked(own))=PPtr::new(wake);
    let (balance,defer,ready,retired,forward,due)=tracked_poll(waiting,next,ticket,
        ptr,available,closed,reserved,older,left,Ghost(live),Ghost(overdue),Ghost(writer));
    let ghost chosen=forward;
    if defer || ready {
        let unused=retired.unwrap().into_inner(Tracked(own));
        return (balance,defer,ready,Some(unused),None,Ghost(chosen),due);
    }
    let ghost id=ticket.unwrap();
    let ghost middle=before.insert(id,ptr);
    let (stale,_)=apply_change(Ghost(before),Ghost(middle),Tracked(&mut *book),
        Ghost(Some(id)),Ghost(Some(ptr)),Tracked(Some(own)),retired,None);
    let ghost updated=*book;
    let wake_peer=take_callback(Ghost(middle),Ghost(waiting@),Tracked(&mut *book),forward);
    proof {
        assert(updated.contains_key(id));
        if let Some((k,_))=chosen {
            assert(k<id);
            assert(!old(book).contains_key(id));
            assert(updated.remove(id)==old(book).remove(id));
            assert(updated.remove(id).contains_key(k));
            assert(old(book).remove(id).contains_key(k));
            assert(updated.remove(id)[k]==updated[k]);
            assert(old(book).remove(id)[k]==old(book)[k]);
            assert(updated[k]==old(book)[k]);
            assert(right_at(updated,k)==right_at(*old(book),k));
            assert(*book==updated.remove(k));
            assert(book.remove(id) =~= updated.remove(id).remove(k));
            assert(updated.remove(id).remove(k)==old(book).remove(id).remove(k));
            assert(old(book).remove(id).remove(k) =~= old(book).remove(k).remove(id));
        }
        assert(book.contains_key(id));
        assert(book[id]==updated[id]);
    }
    (balance,defer,ready,stale,wake_peer,Ghost(chosen),due)
}

// A selected sender loses to a prior reservation while room still
// exists. Between restoration and Drop, invoke the peer with no
// intervening mutation of the writer map.
fn restore_then_drop<T,W,F,B,A:Fn(W)->B,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    writers:&mut BTreeMap<u128,PPtr<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    next:&mut u128,ticket:&mut Option<u128>,used:usize,limit:usize,
    input:&mut Option<PPtr<T>>,Tracked(own):Tracked<PointsTo<T>>,
    wake:W,older:usize,reserved:usize,left:u32,reserved_after:usize,
    dispatch:A,run:R,dispose:D,Ghost(live):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(B,Ghost<Option<(u128,PPtr<W>)>>,Option<F>,Ghost<Seq<Outcome<F>>>,Ghost<Set<u128>>))
    requires btree_map_wf(old(writers)),witnesses(old(writers)@,*old(wr)),
        old(ticket).is_some(),used<limit,limit-used<=older,
        !old(writers)@.contains_key(old(ticket).unwrap()),
        super::earlier(old(writers)@.dom(),old(ticket).unwrap()),
        pending_map(old(writers)@,live,*old(next),*old(ticket),overdue,true,used,limit),
        own.is_init(),*old(input)==Some(own.pptr()),
        reserved==overdue.len(),older==reserved_before(overdue,old(ticket).unwrap()).len(),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),
        forall|worker:W| #[trigger] dispatch.requires((worker,)),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures btree_map_wf(final(writers)),witnesses(final(writers)@,*final(wr)),
        final(ticket).is_none(),final(input).is_none(),
        out.4@==overdue.remove(old(ticket).unwrap()),
        pending_map(final(writers)@,live.remove(old(ticket).unwrap()),*final(next),None,out.4@,true,used,limit),
        out.1@.is_some(),out.1@.unwrap().0<old(ticket).unwrap(),
        dispatch.ensures((delivered_value(*old(wr),out.1@).unwrap(),),out.0),
        *final(wr)==remaining(*old(wr),out.1@),
        out.3@.len()==2,first_failure(out.3@,out.2),disposed(dispose,out.3@),
        run.ensures((Withdrawal::Retire(wake),),out.3@[0]),
        run.ensures((Withdrawal::Discard(Some(own.value())),),out.3@[1]),
{
    let ghost id=ticket.unwrap();
    let (_,_,_,retired,peer,chosen,due)=poll_registered(writers,Tracked(&mut *wr),next,ticket,wake,
        limit-used,false,reserved,older,left,Ghost(live),Ghost(overdue),Ghost(true));
    proof {
        assert(!entitled(old(writers)@,*old(ticket),(limit-used) as usize,false,overdue));
        assert(*ticket==Some(id));
        assert(add_ticket(remove_ticket(live,*old(ticket)),*ticket) =~= live);
        assert(due@.remove(id) =~= overdue.remove(id));
        assert(pending_map(writers@,live,*next,*ticket,due@,true,used,limit));
        assert(retired.is_none());
        assert(wr.contains_key(id) && wr[id].value()==wake);
        assert(!old(wr).contains_key(id));
        assert(remaining(*old(wr),chosen@).remove(id) =~= remaining(*old(wr),chosen@));
    }
    let receipt=dispatch(peer.unwrap());
    let (first,log,_,rest)=cancel_registered(writers,Tracked(&mut *wr),*next,ticket,used,limit,
        input,Tracked(own),reserved_after,run,dispose,Ghost(live),due);
    assert(log@.last()==log@[1]);
    (receipt,chosen,first,log,rest)
}
}
