// Instantiate the real selected send/receive cuts with linear payload
// permissions. The deque and ticket maps refer to the lock boundary.
// Both returned notifications belong to the caller after unlocking.
verus! {
fn owned_push<T,W>(fifo:&mut VecDeque<PPtr<T>>,limit:usize,readers:&mut BTreeMap<u128,W>,
    writers:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,wake:W,value:PPtr<T>,Tracked(item):Tracked<PointsTo<T>>,
    Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,older:usize,reserved:usize,left:u32,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:((),Option<W>,Option<(u128,W)>,Option<(u128,W)>,u32,Ghost<Set<u128>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        matches_fifo(old(fifo)@,*old(rights)),item.is_init(),item.pptr()==value,
        old(fifo)@.len()<=limit,old(ticket).is_some(),w.contains(old(ticket).unwrap()),
        live_ok(old(writers)@,old(writers)@.dom().union(w),*old(next)),
        overdue.subset_of(old(writers)@.dom().union(w)),reserved==overdue.len(),left>0,
        older==reserved_before(overdue,old(ticket).unwrap()).len(),
        old(fifo)@.len()+older<limit,
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        super::minimum_claim(old(readers)@,final(readers)@,out.2),
        super::claim_if(old(writers)@,final(writers)@,out.3,final(fifo)@.len()<limit),
        matches_fifo(final(fifo)@,*final(rights)),
        *final(rights)==old(rights).push(item),
        out.4+1==left,out.5@==overdue.remove(old(ticket).unwrap()),
        final(ticket).is_none(),*final(next)==*old(next),out.1==Some(wake),
        final(fifo)@==old(fifo)@.push(value),
        final(fifo)@.len()==old(fifo)@.len()+1,
        update(old(readers)@,final(readers)@,r,out.2,
            false,final(fifo)@.len() as usize,limit),
        update(old(writers)@,final(writers)@,w.remove(old(ticket).unwrap()),out.3,
            true,final(fifo)@.len() as usize,limit),
{
    let result=push(fifo,limit,readers,writers,next,ticket,wake,value,older,reserved,left,
        Ghost(overdue),Ghost(r),Ghost(w));
    proof {
        rights.tracked_push(item);
        assert forall|i:int| #![trigger rights[i]] 0<=i<rights.len() implies
            rights[i].pptr()==fifo@[i] && rights[i].is_init() by {
            if i<old(rights).len() {assert(old(rights)[i].pptr()==old(fifo)@[i]);}
        }
    }
    result
}

fn owned_pop<T,W>(fifo:&mut VecDeque<PPtr<T>>,limit:usize,readers:&mut BTreeMap<u128,W>,
    writers:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,wake:W,
    Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,older:usize,reserved:usize,left:u32,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(T,Option<W>,Option<(u128,W)>,Option<(u128,W)>,u32,Ghost<Set<u128>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        matches_fifo(old(fifo)@,*old(rights)),
        old(fifo)@.len()<=limit,old(ticket).is_some(),r.contains(old(ticket).unwrap()),
        live_ok(old(readers)@,old(readers)@.dom().union(r),*old(next)),
        overdue.subset_of(old(readers)@.dom().union(r)),reserved==overdue.len(),left>0,
        older==reserved_before(overdue,old(ticket).unwrap()).len(),
        older<old(fifo)@.len(),
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        out.2.is_none() && final(readers)@==old(readers)@,
        super::claim_if(old(writers)@,final(writers)@,out.3,old(fifo)@.len()==limit),
        matches_fifo(final(fifo)@,*final(rights)),
        old(rights).len()>0,out.0==old(rights)[0].value(),*final(rights)==old(rights).drop_first(),
        out.4+1==left,out.5@==overdue.remove(old(ticket).unwrap()),
        final(ticket).is_none(),*final(next)==*old(next),out.1==Some(wake),
        final(fifo)@==old(fifo)@.subrange(1,old(fifo)@.len() as int),
        final(fifo)@.len()==old(fifo)@.len()-1,
        update(old(readers)@,final(readers)@,r.remove(old(ticket).unwrap()),out.2,
            false,final(fifo)@.len() as usize,limit),
        update(old(writers)@,final(writers)@,w,out.3,
            true,final(fifo)@.len() as usize,limit),
{
    let (ptr,unused,reader,writer,left,remaining)=pop(fifo,limit,readers,writers,next,
        ticket,wake,older,reserved,left,Ghost(overdue),Ghost(r),Ghost(w));
    let tracked item=rights.tracked_pop_front();
    proof {
        assert(old(rights)[0].pptr()==ptr);
        assert forall|i:int| #![trigger rights[i]] 0<=i<rights.len() implies
            rights[i].pptr()==fifo@[i] && rights[i].is_init() by {
            assert(old(rights)[i+1].pptr()==old(fifo)@[i+1]);
        }
    }
    (ptr.into_inner(Tracked(item)),unused,reader,writer,left,remaining)
}

// Batch receive is allowed to take the whole FIFO when there is
// unreserved supply. It transfers all rights together or none of them.
fn owned_drain<T,W>(fifo:&mut VecDeque<PPtr<T>>,limit:usize,writers:&mut BTreeMap<u128,W>,
    Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,reserved:usize,
    Ghost(readers):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(Vec<T>,Option<(u128,W)>))
    requires btree_map_wf(old(writers)),matches_fifo(old(fifo)@,*old(rights)),
        old(fifo)@.len()<=limit,state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
        covers(readers,r,old(fifo)@.len()),
    ensures btree_map_wf(final(writers)),matches_fifo(final(fifo)@,*final(rights)),
        covers(readers,r,final(fifo)@.len()),
        update(old(writers)@,final(writers)@,w,out.1,true,final(fifo)@.len() as usize,limit),
        super::claim_if(old(writers)@,final(writers)@,out.1,
            old(fifo)@.len()>reserved && old(fifo)@.len()==limit),
        if old(fifo)@.len()>reserved {
            final(rights).len()==0 && out.0@==view_values(*old(rights))
        } else {
            *final(rights)==*old(rights) && final(fifo)@==old(fifo)@ && out.0@.len()==0
        },
{
    let mut batch=VecDeque::new();
    let (swapped,writer)=drain(fifo,&mut batch,limit,writers,reserved,
        Ghost(readers),Ghost(r),Ghost(w));
    if swapped {
        let values=release_values(batch,Tracked(&mut *rights));
        (values,writer)
    } else {
        (Vec::new(),writer)
    }
}

// Direct admission uses unreserved capacity. A rejected input is
// returned to the caller, never inserted and then reconstructed.
fn offer_now<T,W>(fifo:&mut VecDeque<PPtr<T>>,limit:usize,input:T,reserved:usize,
    readers:&mut BTreeMap<u128,W>,Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,
    Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Result<(),T>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),matches_fifo(old(fifo)@,*old(rights)),
        old(fifo)@.len()<=limit,reserved==overdue.len(),
        state(old(readers)@,selected,false,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(readers)),matches_fifo(final(fifo)@,*final(rights)),
        out.0.is_ok()==(old(rights).len()+overdue.len()<limit),
        super::claim_if(old(readers)@,final(readers)@,out.1,out.0.is_ok()),
        update(old(readers)@,final(readers)@,selected,out.1,false,final(fifo)@.len() as usize,limit),
        if out.0.is_ok() {
            view_values(*final(rights))==view_values(*old(rights)).push(input)
                && final(rights).len()+overdue.len()<=limit
        } else {
            out.0==Err::<(),T>(input) && *final(rights)==*old(rights) && final(fifo)@==old(fifo)@
        },
{
    let (ptr,Tracked(item))=PPtr::new(input);
    let (result,reader)=direct_send(fifo,limit,ptr,reserved,readers,Ghost(selected),Ghost(overdue));
    match result {
        Err(rejected)=>(Err(rejected.into_inner(Tracked(item))),reader),
        Ok(())=>{
            proof {
                rights.tracked_push(item);
                assert forall|i:int| #![trigger rights[i]] 0<=i<rights.len() implies
                    rights[i].pptr()==fifo@[i] && rights[i].is_init() by {
                    if i<old(rights).len() {assert(old(rights)[i].pptr()==old(fifo)@[i]);}
                }
                assert(view_values(*rights) =~= view_values(*old(rights)).push(input));
            }
            (Ok(()),reader)
        }
    }
}

// Rejection when all values are reserved leaves every permission live.
// Success releases the original head and preserves the exact suffix.
fn receive_now<T,W>(fifo:&mut VecDeque<PPtr<T>>,limit:usize,reserved:usize,
    writers:&mut BTreeMap<u128,W>,Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,
    Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<T>,Option<(u128,W)>))
    requires btree_map_wf(old(writers)),matches_fifo(old(fifo)@,*old(rights)),
        old(fifo)@.len()<=limit,reserved==overdue.len(),
        state(old(writers)@,selected,true,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(writers)),matches_fifo(final(fifo)@,*final(rights)),
        out.0.is_some()==(old(rights).len()>overdue.len()),
        super::claim_if(old(writers)@,final(writers)@,out.1,
            out.0.is_some() && old(fifo)@.len()==limit),
        update(old(writers)@,final(writers)@,selected,out.1,true,final(fifo)@.len() as usize,limit),
        if let Some(value)=out.0 {
            old(rights).len()>0 && value==old(rights)[0].value()
                && *final(rights)==old(rights).drop_first() && final(rights).len()>=overdue.len()
        } else {*final(rights)==*old(rights) && final(fifo)@==old(fifo)@},
{
    let (result,writer)=direct_receive(fifo,limit,reserved,writers,Ghost(selected),Ghost(overdue));
    match result {
        None=>(None,writer),
        Some(ptr)=>{
            let tracked item=rights.tracked_pop_front();
            proof {
                assert(old(rights)[0].pptr()==ptr);
                assert forall|i:int| #![trigger rights[i]] 0<=i<rights.len() implies
                    rights[i].pptr()==fifo@[i] && rights[i].is_init() by {
                    assert(old(rights)[i+1].pptr()==old(fifo)@[i+1]);
                }
            }
            (Some(ptr.into_inner(Tracked(item))),writer)
        }
    }
}

// A pending poll supplies the complete cancellation precondition
// for its own registration, including selected but detached tickets.
spec fn pending_map<W>(waiting:Map<u128,W>,live:Set<u128>,next:u128,
    ticket:Option<u128>,overdue:Set<u128>,writer:bool,used:usize,limit:usize)->bool {
    &&& live_ok(waiting,live,next) && overdue.subset_of(live)
    &&& ticket.is_some() ==> live.contains(ticket.unwrap())
    &&& covers(waiting.dom(),live.difference(waiting.dom()),service_count(writer,used,limit))
}

// A slow poll must keep the input live through both suspension and
// budget deferral. Only terminal closure returns the private value.
fn queued_offer<T,W>(fifo:&mut VecDeque<PPtr<T>>,limit:usize,closed:bool,
    input:&mut Option<PPtr<T>>,Tracked(own):Tracked<PointsTo<T>>,
    Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,wake:W,older:usize,reserved:usize,left:u32,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(Option<Result<(),T>>,Tracked<Option<PointsTo<T>>>,Option<W>,
        Option<(u128,W)>,Option<(u128,W)>,u32,Ghost<Set<u128>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        matches_fifo(old(fifo)@,*old(rights)),own.is_init(),*old(input)==Some(own.pptr()),
        old(fifo)@.len()<=limit,
        old(ticket).is_some() ==> old(writers)@.dom().union(w).contains(old(ticket).unwrap()),
        old(ticket).is_none() ==> *old(next)<u128::MAX,
        live_ok(old(writers)@,old(writers)@.dom().union(w),*old(next)),
        overdue.subset_of(old(writers)@.dom().union(w)),reserved==overdue.len(),
        old(ticket).is_some() ==> older==reserved_before(overdue,old(ticket).unwrap()).len(),
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        matches_fifo(final(fifo)@,*final(rights)),
        out.0.is_some()==(left>0 && entitled(old(writers)@,*old(ticket),
            (limit-old(fifo)@.len()) as usize,closed,overdue)),
        out.5+(if out.0.is_some() {1int} else {0int})==left,
        if out.0.is_none() {
            &&& *final(input)==*old(input) && out.1@==Some(own)
            &&& old(ticket).is_some() ==> *final(ticket)==*old(ticket)
            &&& final(ticket).is_none() ==> left==0 && old(ticket).is_none()
            &&& final(fifo)@==old(fifo)@ && *final(rights)==*old(rights)
            &&& final(readers)@==old(readers)@ && out.3.is_none()
            &&& remove_ticket(overdue,*old(ticket)).subset_of(out.6@)
            &&& pending_map(final(writers)@,
                add_ticket(remove_ticket(old(writers)@.dom().union(w),*old(ticket)),*final(ticket)),
                *final(next),*final(ticket),out.6@,true,old(fifo)@.len() as usize,limit)
            &&& old(ticket).is_some() && w.contains(old(ticket).unwrap())
                && !entitled(old(writers)@,*old(ticket),
                    (limit-old(fifo)@.len()) as usize,closed,overdue)
                ==> out.6@.contains(old(ticket).unwrap())
        } else {
            &&& final(input).is_none() && out.1@.is_none() && final(ticket).is_none()
            &&& out.2==Some(wake) && out.6@==remove_ticket(overdue,*old(ticket))
            &&& if closed {
                &&& out.0==Some(Err::<(),T>(own.value())) && *final(rights)==*old(rights)
                &&& final(fifo)@==old(fifo)@ && final(readers)@==old(readers)@
                &&& out.3.is_none() && out.4.is_none()
            } else {
                &&& out.0==Some(Ok::<(),T>(())) && *final(rights)==old(rights).push(own)
                &&& final(fifo)@==old(fifo)@.push(own.pptr())
                &&& super::minimum_claim(old(readers)@,final(readers)@,out.3)
                &&& super::claim_if(old(writers)@,final(writers)@,out.4,final(fifo)@.len()<limit)
            }
        },
{
    let used=fifo.len();
    let prior=*ticket;
    let ghost live=writers@.dom().union(w);
    assert(live.difference(writers@.dom()) =~= w);
    let turn=tracked_poll(writers,next,ticket,wake,limit-used,closed,reserved,older,left,
        Ghost(live),Ghost(overdue),Ghost(true));
    if !turn.2 {
        return (None,Tracked(Some(own)),turn.3,None,turn.4,turn.0,turn.5);
    }
    let value=input.take().unwrap();
    if closed {
        let rejected=value.into_inner(Tracked(own));
        return (Some(Err(rejected)),Tracked(None),turn.3,None,None,turn.0,turn.5);
    }
    let result=payload_transfer::send(fifo,false,limit,value);
    assert(result.is_ok());
    proof {
        rights.tracked_push(own);
        assert forall|i:int| #![trigger rights[i]] 0<=i<rights.len() implies
            rights[i].pptr()==fifo@[i] && rights[i].is_init() by {
            if i<old(rights).len() {assert(old(rights)[i].pptr()==old(fifo)@[i]);}
        }
    }
    let reader=supply(readers,false,used,limit,Ghost(r));
    let writer=match prior {
        Some(id)=>{
            assert(w.contains(id));
            finish_turn(writers,true,used,limit,id,Ghost(w))
        },
        None=>fresh_handoff(writers,used,limit,Ghost(w)),
    };
    (Some(Ok(())),Tracked(None),turn.3,reader,writer,turn.0,turn.5)
}

// Closed readers can drain even a fully reserved queue. Closure has
// detached both waiting maps but does not revoke already queued values.
fn queued_receive<T,W>(fifo:&mut VecDeque<PPtr<T>>,limit:usize,closed:bool,
    Tracked(rights):Tracked<&mut Seq<PointsTo<T>>>,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,wake:W,older:usize,reserved:usize,left:u32,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(Option<Option<T>>,Option<W>,
        Option<(u128,W)>,Option<(u128,W)>,u32,Ghost<Set<u128>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        matches_fifo(old(fifo)@,*old(rights)),
        closed ==> old(readers)@.is_empty() && old(writers)@.is_empty(),
        old(fifo)@.len()<=limit,
        old(ticket).is_some() ==> old(readers)@.dom().union(r).contains(old(ticket).unwrap()),
        old(ticket).is_none() ==> *old(next)<u128::MAX,
        live_ok(old(readers)@,old(readers)@.dom().union(r),*old(next)),
        overdue.subset_of(old(readers)@.dom().union(r)),reserved==overdue.len(),
        old(ticket).is_some() ==> older==reserved_before(overdue,old(ticket).unwrap()).len(),
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        matches_fifo(final(fifo)@,*final(rights)),
        out.0.is_some()==(left>0 && entitled(old(readers)@,*old(ticket),
            old(fifo)@.len() as usize,closed,overdue)),
        out.4+(if out.0.is_some() {1int} else {0int})==left,
        if out.0.is_none() {
            &&& old(ticket).is_some() ==> *final(ticket)==*old(ticket)
            &&& final(ticket).is_none() ==> left==0 && old(ticket).is_none()
            &&& final(fifo)@==old(fifo)@ && *final(rights)==*old(rights)
            &&& final(writers)@==old(writers)@ && out.3.is_none()
            &&& remove_ticket(overdue,*old(ticket)).subset_of(out.5@)
            &&& pending_map(final(readers)@,
                add_ticket(remove_ticket(old(readers)@.dom().union(r),*old(ticket)),*final(ticket)),
                *final(next),*final(ticket),out.5@,false,old(fifo)@.len() as usize,limit)
            &&& old(ticket).is_some() && r.contains(old(ticket).unwrap())
                && !entitled(old(readers)@,*old(ticket),
                    old(fifo)@.len() as usize,closed,overdue)
                ==> out.5@.contains(old(ticket).unwrap())
        } else {
            &&& final(ticket).is_none() && out.1==Some(wake) && out.2.is_none()
            &&& final(readers)@==old(readers)@ && out.5@==remove_ticket(overdue,*old(ticket))
            &&& if old(rights).len()==0 {
                &&& closed && out.0==Some(None::<T>) && *final(rights)==*old(rights)
                &&& final(fifo)@==old(fifo)@ && final(writers)@==old(writers)@ && out.3.is_none()
            } else {
                &&& out.0==Some(Some(old(rights)[0].value()))
                &&& *final(rights)==old(rights).drop_first()
                &&& super::claim_if(old(writers)@,final(writers)@,out.3,old(fifo)@.len()==limit)
                &&& closed ==> out.3.is_none()
            }
        },
{
    let used=fifo.len();
    let ghost live=readers@.dom().union(r);
    assert(live.difference(readers@.dom()) =~= r);
    let turn=tracked_poll(readers,next,ticket,wake,used,closed,reserved,older,left,
        Ghost(live),Ghost(overdue),Ghost(false));
    if !turn.2 {
        return (None,turn.3,turn.4,None,turn.0,turn.5);
    }
    match payload_transfer::receive(fifo,closed) {
        None=>(Some(None),turn.3,None,None,turn.0,turn.5),
        Some(ptr)=>{
            let writer=supply(writers,true,used,limit,Ghost(w));
            let tracked item=rights.tracked_pop_front();
            proof {
                assert(old(rights)[0].pptr()==ptr);
                assert forall|i:int| #![trigger rights[i]] 0<=i<rights.len() implies
                    rights[i].pptr()==fifo@[i] && rights[i].is_init() by {
                    assert(old(rights)[i+1].pptr()==old(fifo)@[i+1]);
                }
                if closed && writer.is_some() {
                    assert(old(writers)@.contains_key(writer.unwrap().0));
                }
            }
            (Some(Some(ptr.into_inner(Tracked(item)))),turn.3,None,writer,turn.0,turn.5)
        }
    }
}

// Withdrawing one live future leaves the same invariant for any
// surviving ticket, independent of the removed callback's result.
fn withdraw_live<W>(waiting:&mut BTreeMap<u128,W>,next:u128,ticket:&mut Option<u128>,
    writer:bool,used:usize,limit:usize,reserved_after:usize,sleepers:usize,
    Ghost(live):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<W>,Option<(u128,W)>,bool,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),used<=limit,old(ticket).is_some(),
        pending_map(old(waiting)@,live,next,*old(ticket),overdue,writer,used,limit),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),
    ensures btree_map_wf(final(waiting)),final(ticket).is_none(),
        ({
            let id=old(ticket).unwrap();
            let rest=live.remove(id);
            &&& out.0.is_some()==old(waiting)@.contains_key(id)
            &&& out.0.is_some() ==> out.1.is_none() && out.0.unwrap()==old(waiting)@[id]
            &&& out.0.is_none() && service_count(writer,used,limit)>0 ==>
                super::minimum_claim(old(waiting)@,final(waiting)@,out.1)
            &&& super::claim_if(old(waiting)@.remove(id),final(waiting)@,out.1,
                out.0.is_none() && service_count(writer,used,limit)>0)
            &&& out.2==(!writer && sleepers>0 && used>reserved_after)
            &&& out.3@==overdue.remove(id)
            &&& pending_map(final(waiting)@,rest,next,None,out.3@,writer,used,limit)
        }),
{
    let ghost id=ticket.unwrap();
    let ghost selected=live.difference(waiting@.dom());
    assert(waiting@.dom().union(selected) =~= live);
    assert forall|j:u128| #[trigger] waiting@.dom().contains(j)
        implies !selected.contains(j) by {}
    let out=super::cancel_live(waiting,writer,used,limit,ticket,reserved_after,sleepers,
        Ghost(selected),Ghost(overdue));
    proof {
        let rest=live.remove(id);
        let chosen=match out.1 {
            Some((k,_))=>selected.remove(id).insert(k),None=>selected.remove(id),
        };
        assert(waiting@.dom().union(chosen)==rest);
        assert(waiting@.dom().subset_of(rest));
        assert(rest.difference(waiting@.dom()) =~= chosen) by {
            assert forall|k:u128| #[trigger] waiting@.dom().contains(k) implies
                !chosen.contains(k) by {}
        }
        assert forall|k:u128| #[trigger] rest.contains(k) implies k<next by {
            assert(live.contains(k));
        }
        assert(selected.contains(id)==out.0.is_none());
    }
    out
}

// The open channel has not broadcast close. This cut begins with a
// registered future, possibly one whose callback has already detached.
// The cancellation projects the destructor-bearing input path.
fn cancel_pending<T,W,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    writers:&mut BTreeMap<u128,W>,next:u128,ticket:&mut Option<u128>,used:usize,limit:usize,
    input:&mut Option<PPtr<T>>,Tracked(own):Tracked<PointsTo<T>>,reserved_after:usize,
    run:R,dispose:D,Ghost(live):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<F>,Ghost<Seq<Outcome<F>>>,Ghost<Option<W>>,
        Ghost<Option<(u128,W)>>,Ghost<Set<u128>>))
    requires btree_map_wf(old(writers)),old(ticket).is_some(),used<=limit,
        pending_map(old(writers)@,live,next,*old(ticket),overdue,true,used,limit),
        own.is_init(),*old(input)==Some(own.pptr()),
        reserved_after==overdue.remove(old(ticket).unwrap()).len(),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures btree_map_wf(final(writers)),final(ticket).is_none(),final(input).is_none(),
        out.4@==overdue.remove(old(ticket).unwrap()),
        pending_map(final(writers)@,live.remove(old(ticket).unwrap()),next,None,out.4@,true,used,limit),
        super::claim_if(old(writers)@.remove(old(ticket).unwrap()),final(writers)@,out.3@,
            out.2@.is_none() && used<limit),
        out.2@.is_some()==old(writers)@.contains_key(old(ticket).unwrap()),
        out.2@.is_some() ==> out.3@.is_none() && out.2@.unwrap()==old(writers)@[old(ticket).unwrap()],
        out.2@.is_none() && used<limit ==> super::minimum_claim(old(writers)@,final(writers)@,out.3@),
        first_failure(out.1@,out.0),disposed(dispose,out.1@),
        out.1@.len()==if out.2@.is_some() || out.3@.is_some() {2int} else {1int},
        out.2@.is_some() ==> run.ensures((Withdrawal::Retire(out.2@.unwrap()),),out.1@[0]),
        out.3@.is_some() ==> run.ensures((Withdrawal::Wake(out.3@.unwrap().1),),out.1@[0]),
        run.ensures((Withdrawal::Discard(Some(own.value())),),out.1@.last()),
{
    let (old_wake,forward,_,rest)=withdraw_live(writers,next,ticket,true,used,limit,
        reserved_after,0,Ghost(live),Ghost(overdue));
    let ghost retired=old_wake;
    let ghost forwarded=forward;
    let next_wake=match forward {Some((_,w))=>Some(w),None=>None};
    let mut value=Some(input.take().unwrap().into_inner(Tracked(own)));
    let (first,log)=withdraw_input(old_wake,next_wake,&mut value,run,dispose);
    (first,log,Ghost(retired),Ghost(forwarded),rest)
}

// A closing sender still owns the unsent value. If cancellation runs
// before notification, neither withdrawal nor forwarding may reclaim
// an observer from the detached close batch.
fn close_then_cancel<T,W,F,R:Fn(Withdrawal<W,T>)->Outcome<F>,D:Fn(F)>(
    fifo:&mut VecDeque<PPtr<T>>,limit:usize,closed:&mut bool,
    Tracked(rights):Tracked<&Seq<PointsTo<T>>>,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,
    ticket:&mut Option<u128>,input:&mut Option<PPtr<T>>,Tracked(own):Tracked<PointsTo<T>>,
    run:R,dispose:D,Ghost(live):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>,next:u128)
    ->(out:((BTreeMap<u128,W>,BTreeMap<u128,W>),Option<F>,Ghost<Seq<Outcome<F>>>))
    requires !*old(closed),btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        matches_fifo(old(fifo)@,*rights),
        old(ticket).is_some(),old(fifo)@.len()<=limit,
        pending_map(old(writers)@,live,next,*old(ticket),overdue,true,old(fifo)@.len() as usize,limit),
        own.is_init(),*old(input)==Some(own.pptr()),
        forall|action:Withdrawal<W,T>| #[trigger] run.requires((action,)),
        forall|failure:F| #[trigger] dispose.requires((failure,)),
    ensures *final(closed),final(fifo)@==old(fifo)@,final(ticket).is_none(),final(input).is_none(),
        matches_fifo(final(fifo)@,*rights),
        btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        final(readers)@.is_empty(),final(writers)@.is_empty(),
        btree_map_wf(&out.0.0),btree_map_wf(&out.0.1),
        out.0.0@==old(readers)@,out.0.1@==old(writers)@,
        out.2@.len()==1,first_failure(out.2@,out.1),disposed(dispose,out.2@),
        run.ensures((Withdrawal::Discard(Some(own.value())),),out.2@[0]),
{
    let (batch,discarded)=close_channel!(
        payload_transfer::close_fifo(fifo,closed,false),
        detach(readers),detach(writers)
    );
    assert(discarded.is_none());
    let (old_wake,forward)=cancel_retry!(
        super::abandon_waiter(writers,ticket),
        retry_ready(true,*closed,fifo.len(),limit),
        extract(writers)
    );
    assert(writers@ =~= Map::<u128,W>::empty());
    assert(old_wake.is_none() && forward.is_none());
    let next_wake=match forward {Some((_,w))=>Some(w),None=>None};
    let mut value=Some(input.take().unwrap().into_inner(Tracked(own)));
    let (first,log)=withdraw_input(old_wake,next_wake,&mut value,run,dispose);
    assert(log@[0]==log@.last());
    (batch.unwrap(),first,log)
}
}
