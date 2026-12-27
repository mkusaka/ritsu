verus! {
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
        *final(rr)==remaining_rights(*old(rr),out.2@),*final(wr)==remaining_rights(*old(wr),out.3@),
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
                &&& *final(wr)==remaining_rights(*old(wr),out.2@)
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
        old(ticket).is_some() && !out.2 ==> *final(ticket)==*old(ticket),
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
            &&& final(book).remove(id)==remaining_rights(*old(book),out.5@).remove(id)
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
    let (stale,wake_peer)=install_after_poll(Ghost(before),Ghost(waiting@),Tracked(&mut *book),
        Ghost(id),ptr,Tracked(own),retired,forward);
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
        *final(wr)==remaining_rights(*old(wr),out.1@),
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
        assert(remaining_rights(*old(wr),chosen@).remove(id) =~= remaining_rights(*old(wr),chosen@));
    }
    let receipt=dispatch(peer.unwrap());
    let (first,log,_,rest)=cancel_registered(writers,Tracked(&mut *wr),*next,ticket,used,limit,
        input,Tracked(own),reserved_after,run,dispose,Ghost(live),due);
    assert(log@.last()==log@[1]);
    (receipt,chosen,first,log,rest)
}

// The first wake destroys its own selected writer. Interpret its
// return at the outer catch boundary, with no second callback. The
// adapter accepts the completed wake and its actual nested result.
fn nested_sender_drop<T,W,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,
    A:Fn(Withdrawal<(W,Option<F>),T>)->Outcome<F>,D:Fn(F)+Copy>(
    writers:&mut BTreeMap<u128,PPtr<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    next:u128,first:u128,target:u128,used:usize,limit:usize,
    outer:&mut Option<PPtr<T>>,Tracked(a):Tracked<PointsTo<T>>,
    inner:&mut Option<PPtr<T>>,Tracked(b):Tracked<PointsTo<T>>,
    one:usize,two:usize,run:R,finish:A,dispose:D,
    Ghost(live):Ghost<Set<u128>>,Ghost(due):Ghost<Set<u128>>)
    ->(out:(Option<F>,Ghost<Option<F>>,Ghost<Seq<Outcome<F>>>,Ghost<Seq<Outcome<F>>>,
        Ghost<Option<(u128,PPtr<W>)>>))
    requires btree_map_wf(old(writers)),witnesses(old(writers)@,*old(wr)),
        used<limit,first<target,!old(writers)@.contains_key(first),old(writers)@.contains_key(target),
        forall|k:u128| #[trigger] old(writers)@.contains_key(k) ==> target<=k,
        pending_map(old(writers)@,live,next,Some(first),due,true,used,limit),
        live.contains(target),one==due.remove(first).len(),two==due.remove(first).remove(target).len(),
        a.is_init(),*old(outer)==Some(a.pptr()),b.is_init(),*old(inner)==Some(b.pptr()),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|action:Withdrawal<(W,Option<F>),T>| #[trigger] finish.requires((action,)),
        forall|w:W,f:Option<F>,r:Outcome<F>|
            #[trigger] finish.ensures((Withdrawal::Wake((w,f)),),r) ==>
                r==match f {Some(e)=>Some((e,false)),None=>None},
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures btree_map_wf(final(writers)),witnesses(final(writers)@,*final(wr)),
        final(outer).is_none(),final(inner).is_none(),
        pending_map(final(writers)@,live.remove(first).remove(target),next,None,
            due.remove(first).remove(target),true,used,limit),
        super::minimum_claim(old(writers)@.remove(target),final(writers)@,out.4@),
        *final(wr)==remaining_rights(old(wr).remove(target),out.4@),
        first_failure(out.2@,out.1@),disposed(dispose,out.2@),
        run.ensures((Withdrawal::Discard(Some(b.value())),),out.2@.last()),
        if let Some((id,_))=out.4@ {
            old(wr).contains_key(id) && target<id && out.2@.len()==2 &&
                run.ensures((Withdrawal::Wake(old(wr)[id].value()),),out.2@[0])
        } else {out.2@.len()==1},
        out.3@.len()==2,first_failure(out.3@,out.0),disposed(dispose,out.3@),
        finish.ensures((Withdrawal::Wake((old(wr)[target].value(),out.1@)),),out.3@[0]),
        finish.ensures((Withdrawal::Discard(Some(a.value())),),out.3@[1]),
        out.1@.is_some() ==> out.0==out.1@,
{
    let ghost before=writers@;
    let mut ticket=Some(first);
    let (retired,chosen,_,rest)=withdraw_live(writers,next,&mut ticket,true,used,limit,
        one,0,Ghost(live),Ghost(due));
    proof {
        assert(!before.is_empty());
        assert(super::minimum_claim(before,writers@,chosen));
        assert(chosen.is_some());
        let k=chosen.unwrap().0;
        assert(k<=target && before.contains_key(k));
        assert(k==target && old(wr).contains_key(target));
        assert(removal(before,writers@,chosen));
        assert(before.remove(first) =~= before);
    }
    let wake=take_callback(Ghost(before),Ghost(writers@),Tracked(&mut *wr),chosen).unwrap();
    assert(wake==old(wr)[target].value());
    assert(*wr==old(wr).remove(target));
    assert(!wr.contains_key(target));
    let mut nested=Some(target);
    let (fault,log,peer,_)=cancel_registered(writers,Tracked(&mut *wr),next,&mut nested,
        used,limit,inner,Tracked(b),two,run,dispose,Ghost(live.remove(first)),rest);
    proof {
        if let Some((k,_))=peer@ {
            assert(before.remove(target).contains_key(k));
            assert(before.contains_key(k) && old(wr).contains_key(k));
            assert(target<k);
        }
    }
    let ghost nested_fault=fault;
    let mut value=Some(outer.take().unwrap().into_inner(Tracked(a)));
    let (saved,outer_log)=withdraw_input(None,Some((wake,fault)),&mut value,finish,dispose);
    proof {
        let l=outer_log@;
        assert(l.last()==l[1]);
        if nested_fault.is_some() {
            assert(l[0]==Some((nested_fault.unwrap(),false)));
            assert(eligible(l[0]));
            assert(saved.is_some());
            let i=choose|i:int| #![trigger l[i]] 0<=i<l.len() && l[i]==Some((saved.unwrap(),false))
                && forall|j:int| #![trigger l[j]] 0<=j<i ==> !eligible(l[j]);
            assert(i==0);
        }
    }
    (saved,Ghost(nested_fault),log,outer_log,peer)
}
}

verus! {
// A fresh exclusive borrow cannot coexist with a pollable operation
// on the same side. A forgotten future may nevertheless leave a single
// queued registration. Only the observer is recovered, never its value.
// Exhaustion still permits a refresh. The next selection must return
// the new observer even when the ticket counter has reached its limit.
fn recover_exclusive<W>(waiting:&mut BTreeMap<u128,PPtr<W>>,
    Tracked(book):Tracked<&mut WakeRights<W>>,next:&mut u128,id:u128,
    replacement:W,left:u32,Ghost(writer):Ghost<bool>)
    ->(out:(W,W,u32))
    requires btree_map_wf(old(waiting)),witnesses(old(waiting)@,*old(book)),
        old(waiting)@.dom()==set![id],live_ok(old(waiting)@,set![id],*old(next)),
    ensures btree_map_wf(final(waiting)),final(waiting)@.is_empty(),final(book).is_empty(),
        out.0==old(book)[id].value(),out.1==replacement,out.2==left,
{
    let ghost members=waiting@.dom();
    let mut ticket=super::first(waiting);
    proof {
        assert(old(waiting)@.contains_key(id) && old(book).contains_key(id));
        assert(!old(waiting)@.is_empty());
        assert(ticket.is_some());
        assert(old(waiting)@.contains_key(ticket.unwrap()));
        assert(ticket==Some(id));
        assert(reserved_before(Set::empty(),id) =~= Set::empty());
        assert(covers(old(waiting)@.dom(),set![id].difference(old(waiting)@.dom()),demand(writer,0nat)));
    }
    let (remaining,defer,ready,prior,forward,chosen,_)=poll_registered(
        waiting,Tracked(&mut *book),next,&mut ticket,replacement,0,false,0,0,left,
        Ghost(members),Ghost(Set::<u128>::empty()),Ghost(writer));
    proof {
        assert(!defer && !ready && ticket==Some(id));
        assert(prior==Some(old(book)[id].value()));
        assert(forward.is_none() && chosen@.is_none());
        assert(book.dom() =~= set![id]);
        assert(book.remove(id) =~= Map::empty());
        assert(waiting@.dom()==set![id]);
    }
    let ghost before=waiting@;
    let selected=super::select_retry(waiting,Ghost(Set::empty()),Ghost(0nat));
    proof {
        assert(!before.is_empty() && selected.is_some());
        assert(before.contains_key(selected.unwrap().0));
        assert(selected.unwrap().0==id);
        assert(removal(before,waiting@,selected));
        assert(waiting@ =~= Map::empty());
    }
    let delivered=take_callback(Ghost(before),Ghost(waiting@),Tracked(&mut *book),selected);
    assert(*book =~= Map::empty());
    (prior.unwrap(),delivered.unwrap(),remaining)
}
}

verus! {
// Keep the exact detached FIFO permissions live across the writer
// callback. A failure receipt belongs to the writer alone. The callback
// only sees its observer, not the caller's detached storage.
fn dispatch_batch<T,W,R,A:Fn(W)->R>(
    fifo:&mut VecDeque<PPtr<T>>,limit:usize,writers:&mut BTreeMap<u128,PPtr<W>>,
    Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,Tracked(book):Tracked<&mut WakeRights<W>>,
    reserved:usize,action:A,Ghost(readers):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,
    Ghost(w):Ghost<Set<u128>>)
    ->(out:(Vec<T>,Ghost<Option<(u128,PPtr<W>)>>,Option<R>))
    requires btree_map_wf(old(writers)),matches_fifo(old(fifo)@,*old(rights)),
        witnesses(old(writers)@,*old(book)),
        forall|observer:W| #[trigger] action.requires((observer,)),
        old(fifo)@.len()<=limit,state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
        covers(readers,r,old(fifo)@.len()),
    ensures btree_map_wf(final(writers)),matches_fifo(final(fifo)@,*final(rights)),
        witnesses(final(writers)@,*final(book)),
        *final(book)==remaining_rights(*old(book),out.1@),
        super::claim_if(old(writers)@,final(writers)@,out.1@,
            old(fifo)@.len()>reserved && old(fifo)@.len()==limit),
        dispatched(*old(book),out.1@,out.2,action),
        if old(fifo)@.len()>reserved {
            final(rights).len()==0 && out.0@==view_values(*old(rights))
        } else {
            *final(rights)==*old(rights) && final(fifo)@==old(fifo)@
                && out.0@.len()==0 && out.2.is_none()
        },
{
    let mut batch=VecDeque::new();
    let ghost before=writers@;
    let (swapped,writer)=drain(fifo,&mut batch,limit,writers,reserved,
        Ghost(readers),Ghost(r),Ghost(w));
    let ghost chosen=writer;
    assert(removal(before,writers@,writer));
    let callback=take_callback(Ghost(before),Ghost(writers@),Tracked(&mut *book),writer);
    let receipt=match callback {Some(observer)=>Some(action(observer)),None=>None};
    proof {
        if let Some((k,_))=chosen {assert(old(book).contains_key(k));}
        assert(dispatched(*old(book),chosen,receipt,action));
    }
    if swapped {
        let values=release_values(batch,Tracked(&mut *rights));
        (values,Ghost(chosen),receipt)
    } else {
        (Vec::new(),Ghost(chosen),receipt)
    }
}
}

verus! {
// Selected reader with positive budget. Retire the prepared observer
// before invoking the writer and retain the dequeued item through both.
fn dispatch_reader<T,W,D,R,B:FnOnce(W)->D,A:Fn(W)->R>(
    fifo:&mut VecDeque<PPtr<T>>,limit:usize,
    readers:&mut BTreeMap<u128,PPtr<W>>,writers:&mut BTreeMap<u128,PPtr<W>>,
    Tracked(rr):Tracked<&WakeRights<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,
    Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,older:usize,reserved:usize,left:u32,
    retire:B,action:A,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(T,u32,Ghost<Option<(u128,PPtr<W>)>>,D,Option<R>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        matches_fifo(old(fifo)@,*old(rights)),
        old(fifo)@.len()<=limit,old(ticket).is_some(),r.contains(old(ticket).unwrap()),
        live_ok(old(readers)@,old(readers)@.dom().union(r),*old(next)),
        overdue.subset_of(old(readers)@.dom().union(r)),reserved==overdue.len(),left>0,
        older==reserved_before(overdue,old(ticket).unwrap()).len(),
        older<old(fifo)@.len(),
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
        witnesses(old(readers)@,*rr),witnesses(old(writers)@,*old(wr)),
        retire.requires((wake,)),forall|observer:W| #[trigger] action.requires((observer,)),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        final(readers)@==old(readers)@,witnesses(final(readers)@,*rr),
        witnesses(final(writers)@,*final(wr)),*final(wr)==remaining_rights(*old(wr),out.2@),
        super::claim_if(old(writers)@,final(writers)@,out.2@,old(fifo)@.len()==limit),
        matches_fifo(final(fifo)@,*final(rights)),
        old(rights).len()>0,out.0==old(rights)[0].value(),*final(rights)==old(rights).drop_first(),
        final(ticket).is_none(),*final(next)==*old(next),out.1+1==left,
        retire.ensures((wake,),out.3),dispatched(*old(wr),out.2@,out.4,action),
{
    let ghost before=writers@;
    let (ptr,Tracked(right))=PPtr::new(wake);
    let (value,unused,_,writer,balance,_)=owned_pop(fifo,limit,readers,writers,next,ticket,
        ptr,Tracked(&mut *rights),older,reserved,left,Ghost(overdue),Ghost(r),Ghost(w));
    let ghost chosen=writer;
    assert(removal(before,writers@,writer));
    let old_wake=unused.unwrap().into_inner(Tracked(right));
    let peer=take_callback(Ghost(before),Ghost(writers@),Tracked(&mut *wr),writer);
    let retired=retire(old_wake);
    let delivered=match peer {Some(observer)=>Some(action(observer)),None=>None};
    proof {
        if let Some((k,_))=chosen {assert(old(wr).contains_key(k));}
    }
    (value,balance,Ghost(chosen),retired,delivered)
}
}

verus! {
// One released reader reservation makes exactly one item available to
// a sleeping receiver. Replay the case where that receiver acquires the
// mutex before the forwarded reader polls. Include both possible orders
// of sleep enrollment and cancellation. The writer notification from
// the pop and the forwarded reader remain independently owned.
fn release_to_sleeper<T,W>(
    fifo:&mut VecDeque<PPtr<T>>,limit:usize,sleepers:&mut usize,wait_first:bool,
    readers:&mut BTreeMap<u128,PPtr<W>>,writers:&mut BTreeMap<u128,PPtr<W>>,
    Tracked(rr):Tracked<&mut WakeRights<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,next:u128,ticket:&mut Option<u128>,
    reserved_after:usize,Ghost(live):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>,
    Ghost(w):Ghost<Set<u128>>)
    ->(out:(T,bool,Option<W>,Option<W>,Ghost<Option<(u128,PPtr<W>)>>,Ghost<Option<(u128,PPtr<W>)>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        witnesses(old(readers)@,*old(rr)),witnesses(old(writers)@,*old(wr)),
        matches_fifo(old(fifo)@,*old(rights)),old(fifo)@.len()<=limit,
        old(ticket).is_some(),!old(readers)@.contains_key(old(ticket).unwrap()),
        overdue.contains(old(ticket).unwrap()),old(fifo)@.len()==overdue.len(),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),*old(sleepers)<usize::MAX,
        pending_map(old(readers)@,live,next,*old(ticket),overdue,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
    ensures final(ticket).is_none(),out.1==(wait_first || *old(sleepers)>0),
        *final(sleepers)==*old(sleepers),
        matches_fifo(final(fifo)@,*final(rights)),final(rights).len()==reserved_after,
        old(rights).len()>0,out.0==old(rights)[0].value(),*final(rights)==old(rights).drop_first(),
        witnesses(final(readers)@,*final(rr)),witnesses(final(writers)@,*final(wr)),
        super::minimum_claim(old(readers)@,final(readers)@,out.4@),
        super::claim_if(old(writers)@,final(writers)@,out.5@,old(fifo)@.len()==limit),
        out.2==delivered_value(*old(rr),out.4@),out.3==delivered_value(*old(wr),out.5@),
        *final(rr)==remaining_rights(*old(rr),out.4@),*final(wr)==remaining_rights(*old(wr),out.5@),
{
    let ghost r=readers@;
    let ghost b=writers@;
    let used=fifo.len();
    assert(used==reserved_after+1);
    if wait_first {
        let parked=super::enroll(sleepers,unreserved(used,used),false);
        assert(parked);
    }
    let (removed,reader,notify,rest)=withdraw_live(readers,next,ticket,false,used,limit,
        reserved_after,*sleepers,Ghost(live),Ghost(overdue));
    assert(removed.is_none());
    if wait_first {
        assert(notify);
        super::resume(sleepers);
    }
    let parked=super::enroll(sleepers,unreserved(used,reserved_after),false);
    assert(!parked);
    let ghost first=reader;
    assert(removal(r,readers@,reader));
    let forward=take_callback(Ghost(r),Ghost(readers@),Tracked(&mut *rr),reader);
    let (item,writer)=receive_now(fifo,limit,reserved_after,writers,Tracked(&mut *rights),
        Ghost(w),rest);
    let ghost second=writer;
    assert(removal(b,writers@,writer));
    let returned=take_callback(Ghost(b),Ghost(writers@),Tracked(&mut *wr),writer);
    (item.unwrap(),notify,forward,returned,Ghost(first),Ghost(second))
}
}
