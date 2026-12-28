// The same first cut for queued_receive (with slot permissions) and
// recv_many (with arbitrary values). None is pending; Some(None) is EOF.
verus! {
fn fair_receive<T,W>(fifo:&mut VecDeque<T>,limit:usize,closed:bool,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,wake:W,older:usize,reserved:usize,left:u32,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(Option<Option<T>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>,u32,Ghost<Set<u128>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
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
        out.0.is_some()==(left>0 && entitled(old(readers)@,*old(ticket),
            old(fifo)@.len() as usize,closed,overdue)),
        out.4+(if out.0.is_some() {1int} else {0int})==left,
        remove_ticket(out.5@,*final(ticket))==remove_ticket(overdue,*old(ticket)),
        if out.0.is_none() {
            &&& old(ticket).is_some() ==> *final(ticket)==*old(ticket)
            &&& final(ticket).is_none() ==> left==0 && old(ticket).is_none()
            &&& final(fifo)@==old(fifo)@
            &&& final(writers)@==old(writers)@ && out.3.is_none()
            &&& remove_ticket(overdue,*old(ticket)).subset_of(out.5@)
            &&& pending_map(final(readers)@,
                add_ticket(remove_ticket(old(readers)@.dom().union(r),*old(ticket)),*final(ticket)),
                *final(next),*final(ticket),out.5@,false,old(fifo)@.len() as usize,limit)
            &&& old(ticket).is_some() && r.contains(old(ticket).unwrap())
                && !entitled(old(readers)@,*old(ticket),old(fifo)@.len() as usize,closed,overdue)
                ==> out.5@.contains(old(ticket).unwrap())
        } else {
            &&& final(ticket).is_none() && out.1==Some(wake) && out.2.is_none()
            &&& final(readers)@==old(readers)@ && out.5@==remove_ticket(overdue,*old(ticket))
            &&& if old(fifo)@.len()==0 {
                &&& closed && out.0==Some(None::<T>)
                &&& final(fifo)@==old(fifo)@ && final(writers)@==old(writers)@ && out.3.is_none()
            } else {
                &&& out.0==Some(Some(old(fifo)@[0]))
                &&& final(fifo)@==old(fifo)@.skip(1)
                &&& super::claim_if(old(writers)@,final(writers)@,out.3,old(fifo)@.len()==limit)
                &&& update(old(writers)@,final(writers)@,w,out.3,true,final(fifo)@.len() as usize,limit)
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
        Some(value)=>{
            let writer=supply(writers,true,used,limit,Ghost(w));
            if closed && writer.is_some() {
                assert(old(writers)@.contains_key(writer.unwrap().0));
            }
            (Some(Some(value)),turn.3,None,writer,turn.0,turn.5)
        }
    }
}

// `after` reads the overdue count excluding this call. A lost race can
// add this ticket, but withdrawal removes it again. Model immediate drop
// or preserve the pending invariant for a later cut with intervening polls.
fn recv_many<T,W>(fifo:&mut VecDeque<T>,dest:&mut Vec<T>,limit:usize,capacity:usize,closed:bool,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,wake:W,older:usize,reserved:usize,after:usize,left:u32,
    cancel:bool,sleepers:usize,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(Option<usize>,Option<(u128,W)>,Ghost<Set<u128>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        closed ==> old(readers)@.is_empty() && old(writers)@.is_empty(),
        old(fifo)@.len()<=capacity,
        limit==0 ==> old(ticket).is_none(),
        old(ticket).is_some() ==> old(readers)@.dom().union(r).contains(old(ticket).unwrap()),
        old(ticket).is_none() ==> *old(next)<u128::MAX,
        live_ok(old(readers)@,old(readers)@.dom().union(r),*old(next)),
        overdue.subset_of(old(readers)@.dom().union(r)),reserved==overdue.len(),
        after==remove_ticket(overdue,*old(ticket)).len(),
        old(ticket).is_some() ==> older==reserved_before(overdue,old(ticket).unwrap()).len(),
        state(old(readers)@,r,false,old(fifo)@.len() as usize,capacity),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,capacity),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        out.0.is_some()==(limit==0 || (left>0 && entitled(old(readers)@,*old(ticket),
            old(fifo)@.len() as usize,closed,overdue))),
        final(fifo)@.len()<=capacity,
        out.0.is_some() || cancel ==> final(ticket).is_none(),
        if out.0.is_none() {
            &&& final(fifo)@==old(fifo)@ && final(dest)@==old(dest)@
            &&& out.1.is_none() && final(writers)@==old(writers)@
            &&& !cancel ==> pending_map(final(readers)@,
                add_ticket(remove_ticket(old(readers)@.dom().union(r),*old(ticket)),*final(ticket)),
                *final(next),*final(ticket),out.2@,false,final(fifo)@.len() as usize,capacity)
        } else {
            let n=out.0.unwrap();
            &&& n<=limit
            &&& (n==0) == (limit==0 || (closed && old(fifo)@.len()==0))
            &&& final(dest)@.len()==old(dest)@.len()+n
            &&& final(dest)@==old(dest)@ + old(fifo)@.take(n as int)
            &&& final(fifo)@==old(fifo)@.skip(n as int)
            &&& capacity-final(fifo)@.len()==capacity-old(fifo)@.len()+n
            &&& out.2@==remove_ticket(overdue,*old(ticket))
            &&& !closed && n>0 ==> final(fifo)@.len()>=
                (if old(fifo)@.len()>after {after as int} else {old(fifo)@.len()-1})
            &&& n<limit ==> final(fifo)@.len()==0 || (!closed && final(fifo)@.len()<=after)
            &&& super::claim_if(old(writers)@,final(writers)@,out.1,n>0 && old(fifo)@.len()==capacity)
            &&& update(old(writers)@,final(writers)@,w,out.1,true,final(fifo)@.len() as usize,capacity)
        },
{
    if limit==0 {return (Some(0),None,Ghost(overdue));}
    let (result,_,_,writer,_,remaining)=fair_receive(fifo,capacity,closed,readers,writers,
        next,ticket,wake,older,reserved,left,Ghost(overdue),Ghost(r),Ghost(w));
    let first=match result {
        None=>{
            if cancel && ticket.is_some() {
                let ghost live=add_ticket(remove_ticket(old(readers)@.dom().union(r),*old(ticket)),*ticket);
                let withdrawal=withdraw_live(readers,*next,ticket,false,fifo.len(),capacity,after,
                    sleepers,Ghost(live),remaining);
                return (None,None,withdrawal.3);
            }
            return (None,None,remaining);
        },
        Some(None)=>return (Some(0),None,remaining),
        Some(Some(value))=>value,
    };
    let rest=fifo.len();
    let free=if closed {rest} else {unreserved(rest,after)};
    let count=super::batch::append(fifo,dest,first,free,limit);
    proof {
        assert(dest@ =~= old(dest)@ + old(fifo)@.take(count as int));
        assert(fifo@ =~= old(fifo)@.skip(count as int));
        assert(service_count(true,rest,capacity)==service_count(true,fifo@.len() as usize,capacity));
    }
    (Some(count),writer,remaining)
}
}
