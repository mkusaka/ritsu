// Compose the FairQueue reservation logic with the actual deque,
// subscription poll, writer eligibility and observer movement. The
// enclosing mutex is held throughout each transaction.
mod transaction {
include!("composed.rs");
use super::{admits,ahead as reserved_before,covers,demand,finish_turn,join_waiting,service_count,supply,unreserved};

verus! {
fn arrive<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,wake:W,writer:bool,
    available:usize,reserved:usize,Ghost(selected):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(bool,Option<W>,Option<u128>))
    requires btree_map_wf(old(q)),fresh(old(q)@,*old(next)),
        *old(next)<u128::MAX || available>reserved,
        forall|j:u128| #[trigger] selected.contains(j) ==> j < *old(next),
        overdue.subset_of(old(q)@.dom().union(selected)),reserved==overdue.len(),
        covers(old(q)@.dom(),selected,demand(writer,available as nat)),
    ensures btree_map_wf(final(q)),fresh(final(q)@,*final(next)),
        covers(final(q)@.dom(),selected,demand(writer,available as nat)),
        out.0==(available>overdue.len()),
        if out.0 {
            out.1==Some(wake) && out.2.is_none() && final(q)@==old(q)@ && *final(next)==*old(next)
        } else {
            out.1.is_none() && out.2==Some(*old(next)) && *final(next)==*old(next)+1
                && final(q)@==old(q)@.insert(*old(next),wake)
        },
{
    let mut ticket=None;
    let ready=unreserved(available,reserved)>0;
    let (granted,old_waker)=poll_retry(q,next,&mut ticket,wake,ready);
    if !granted {
        proof {
            let id=*old(next);
            let keys=old(q)@.dom();
            assert forall|j:u128| #[trigger] overdue.contains(j) implies j<id by {
                if !selected.contains(j) {assert(old(q)@.contains_key(j));}
            }
            assert(reserved_before(overdue,id) =~= overdue);
            join_waiting(keys,selected,overdue,id,demand(writer,available as nat));
            assert(q@.dom() =~= keys.insert(id));
        }
    }
    (granted,old_waker,ticket)
}

spec fn state<W>(q:Map<u128,W>,selected:Set<u128>,writer:bool,used:usize,limit:usize)->bool {
    &&& used<=limit
    &&& forall|j:u128| #[trigger] q.dom().contains(j) ==> !selected.contains(j)
    &&& covers(q.dom(),selected,service_count(writer,used,limit))
}

spec fn update<W>(before:Map<u128,W>,after:Map<u128,W>,selected:Set<u128>,
    picked:Option<(u128,W)>,writer:bool,used:usize,limit:usize)->bool {
    match picked {
        Some((k,w))=>before.contains_key(k) && before[k]==w && after==before.remove(k)
            && covers(after.dom(),selected.insert(k),service_count(writer,used,limit)),
        None=>after==before && covers(after.dom(),selected,service_count(writer,used,limit)),
    }
}

// A successful selected writer appends once and returns the new
// observer unused. Both queues use the same occupancy under the lock.
fn push<T,W>(fifo:&mut VecDeque<T>,limit:usize,readers:&mut BTreeMap<u128,W>,
    writers:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,wake:W,value:T,
    older:usize,Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:((),Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        old(fifo)@.len()<=limit,old(ticket).is_some(),w.contains(old(ticket).unwrap()),
        fresh(old(writers)@,*old(next)),
        older==reserved_before(overdue,old(ticket).unwrap()).len(),
        old(fifo)@.len()+older<limit,
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        final(ticket).is_none(),*final(next)==*old(next),out.1==Some(wake),
        final(fifo)@==old(fifo)@.push(value),
        final(fifo)@.len()==old(fifo)@.len()+1,
        update(old(readers)@,final(readers)@,r,out.2,
            false,final(fifo)@.len() as usize,limit),
        update(old(writers)@,final(writers)@,w.remove(old(ticket).unwrap()),out.3,
            true,final(fifo)@.len() as usize,limit),
{
    let used=fifo.len();
    let id=ticket.unwrap();
    assert(!writers@.dom().contains(id));
    let ready=admits(limit-used,older);
    let (granted,retired)=poll_retry(writers,next,ticket,wake,ready);
    assert(granted);
    let result=payload_transfer::send(fifo,false,limit,value);
    assert(result.is_ok());
    let reader=supply(readers,false,used,limit,Ghost(r));
    let writer=finish_turn(writers,true,used,limit,id,Ghost(w));
    ((),retired,reader,writer)
}

// A successful selected reader consumes exactly the head and returns the new
// observer unused. Both queues use the same occupancy under the lock.
fn pop<T,W>(fifo:&mut VecDeque<T>,limit:usize,readers:&mut BTreeMap<u128,W>,
    writers:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,wake:W,
    older:usize,Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(T,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        old(fifo)@.len()<=limit,old(ticket).is_some(),r.contains(old(ticket).unwrap()),
        fresh(old(readers)@,*old(next)),
        older==reserved_before(overdue,old(ticket).unwrap()).len(),
        older<old(fifo)@.len(),
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        final(ticket).is_none(),*final(next)==*old(next),out.1==Some(wake),
        out.0==old(fifo)@[0],final(fifo)@==old(fifo)@.subrange(1,old(fifo)@.len() as int),
        final(fifo)@.len()==old(fifo)@.len()-1,
        update(old(readers)@,final(readers)@,r.remove(old(ticket).unwrap()),out.2,
            false,final(fifo)@.len() as usize,limit),
        update(old(writers)@,final(writers)@,w,out.3,
            true,final(fifo)@.len() as usize,limit),
{
    let used=fifo.len();
    let id=ticket.unwrap();
    assert(!readers@.dom().contains(id));
    let ready=admits(used,older);
    let (granted,retired)=poll_retry(readers,next,ticket,wake,ready);
    assert(granted);
    let value=payload_transfer::receive(fifo,false).unwrap();
    let reader=finish_turn(readers,false,used,limit,id,Ghost(r));
    let writer=supply(writers,true,used,limit,Ghost(w));
    (value,retired,reader,writer)
}

// A blocking batch consumes every value after passing the unreserved
// guard. This can include items needed by overdue readers. No reader
// ticket changes hands. Writers still have a retry while space remains.
fn drain<T,W>(fifo:&mut VecDeque<T>,out:&mut VecDeque<T>,limit:usize,
    writers:&mut BTreeMap<u128,W>,reserved:usize,
    Ghost(readers):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(result:(bool,Option<(u128,W)>))
    requires btree_map_wf(old(writers)),old(out)@.len()==0,
        old(fifo)@.len()<=limit,
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
        covers(readers,r,old(fifo)@.len()),
    ensures btree_map_wf(final(writers)),result.0==(old(fifo)@.len()>reserved),
        covers(readers,r,final(fifo)@.len()),
        update(old(writers)@,final(writers)@,w,result.1,true,final(fifo)@.len() as usize,limit),
        if result.0 {
            final(fifo)@.len()==0 && final(out)@==old(fifo)@
        } else {
            final(fifo)@==old(fifo)@ && final(out)@==old(out)@
                && final(writers)@==old(writers)@ && result.1.is_none()
        },
{
    let before=fifo.len();
    if unreserved(before,reserved)==0 {return (false,None);}
    let ok=payload_transfer::batch(fifo,out);
    assert(ok);
    let wake=supply(writers,true,before,limit,Ghost(w));
    assert(service_count(true,(before-1) as usize,limit)==service_count(true,0,limit));
    (true,wake)
}
}
}

// Expand the second set of shared macros only after the nested client.
include!("fair_channel.rs");
