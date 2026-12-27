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
}
