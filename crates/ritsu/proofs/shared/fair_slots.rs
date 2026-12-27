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
}
