// Compose the FairQueue reservation logic with the actual deque,
// subscription poll, writer eligibility and observer movement. The
// enclosing mutex is held throughout each transaction.
mod quota { include!("../../verus-async/proofs/budget.rs"); }
#[path = "../src/channel/wake_pair.rs"]
mod wake_pair;
mod transaction {
include!("composed.rs");
use vstd::simple_pptr::PPtr;
include!("shared/fifo_slots.rs");
include!("support/failure.rs");
include!("shared/visits.rs");
include!("shared/withdraw_input.rs");
include!("../src/close_channel.rs");
include!("../src/channel/drop_retry.rs");
include!("shared/fair_slots.rs");
include!("../../verus-async/temporal/registered_observers.rs");
include!("shared/fair_observers.rs");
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
    older:usize,reserved:usize,left:u32,Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:((),Option<W>,Option<(u128,W)>,Option<(u128,W)>,u32,Ghost<Set<u128>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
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
        out.4+1==left,out.5@==overdue.remove(old(ticket).unwrap()),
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
    let ghost live=writers@.dom().union(w);
    assert(live.difference(writers@.dom()) =~= w);
    let turn=tracked_poll(writers,next,ticket,wake,limit-used,false,reserved,older,left,
        Ghost(live),Ghost(overdue),Ghost(true));
    assert(turn.2);
    let result=payload_transfer::send(fifo,false,limit,value);
    assert(result.is_ok());
    let reader=supply(readers,false,used,limit,Ghost(r));
    let writer=finish_turn(writers,true,used,limit,id,Ghost(w));
    ((),turn.3,reader,writer,turn.0,turn.5)
}

// A guarded callback returns normally even if the user wake panics.
// Its observation can encode the caught failure. The other receipt
// must still exist whenever a second selection was made.
#[verifier::prophetic]
spec fn notified<W,R,A:Fn(W)->R>(selected:Option<(u128,W)>,result:Option<R>,action:A)->bool {
    match selected {
        None=>result.is_none(),
        Some((_,w))=>result.is_some() && action.ensures((w,),result.unwrap()),
    }
}

fn deliver_push<T,W,R,A:Fn(W)->R>(fifo:&mut VecDeque<T>,limit:usize,readers:&mut BTreeMap<u128,W>,
    writers:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,wake:W,value:T,action:A,
    older:usize,reserved:usize,left:u32,Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(Option<W>,u32,Ghost<Option<(u128,W)>>,Ghost<Option<(u128,W)>>,Option<R>,Option<R>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        old(fifo)@.len()<=limit,old(ticket).is_some(),w.contains(old(ticket).unwrap()),
        live_ok(old(writers)@,old(writers)@.dom().union(w),*old(next)),
        overdue.subset_of(old(writers)@.dom().union(w)),reserved==overdue.len(),left>0,
        older==reserved_before(overdue,old(ticket).unwrap()).len(),
        old(fifo)@.len()+older<limit,
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
        forall|item:W| #[trigger] action.requires((item,)),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        super::minimum_claim(old(readers)@,final(readers)@,out.2@),
        super::claim_if(old(writers)@,final(writers)@,out.3@,final(fifo)@.len()<limit),
        out.0==Some(wake),out.1+1==left,final(ticket).is_none(),*final(next)==*old(next),
        final(fifo)@==old(fifo)@.push(value),
        update(old(readers)@,final(readers)@,r,out.2@,false,final(fifo)@.len() as usize,limit),
        update(old(writers)@,final(writers)@,w.remove(old(ticket).unwrap()),out.3@,
            true,final(fifo)@.len() as usize,limit),
        notified(out.3@,out.4,action),notified(out.2@,out.5,action),
{
    let (_,unused,reader,writer,remaining,_)=push(fifo,limit,readers,writers,next,ticket,
        wake,value,older,reserved,left,Ghost(overdue),Ghost(r),Ghost(w));
    let ghost picked_reader=reader;
    let ghost picked_writer=writer;
    let to_writer=match writer {Some((_,item))=>Some(item),None=>None};
    let to_reader=match reader {Some((_,item))=>Some(item),None=>None};
    let (one,two)=super::wake_pair::deliver(to_writer,to_reader,action);
    (unused,remaining,Ghost(picked_reader),Ghost(picked_writer),one,two)
}

// A reader selected by publication can be cancelled before dispatch.
// This cut assumes no intervening dequeue. Cancellation transfers the
// next reader's retry. Neither callback in the stale pair owns it.
fn cancel_before_delivery<T,W,R,A:Fn(W)->R>(
    fifo:&mut VecDeque<T>,limit:usize,value:T,readers:&mut BTreeMap<u128,W>,
    writer:Option<W>,action:A,Ghost(selected):Ghost<Set<u128>>,
)->(out:(Ghost<(u128,W)>,Option<(u128,W)>,Option<R>,R))
    requires btree_map_wf(old(readers)),!old(readers)@.is_empty(),
        old(fifo)@.len()<limit,
        state(old(readers)@,selected,false,old(fifo)@.len() as usize,limit),
        forall|item:W| #[trigger] action.requires((item,)),
    ensures btree_map_wf(final(readers)),final(fifo)@==old(fifo)@.push(value),
        super::minimum_claim(old(readers)@,old(readers)@.remove(out.0@.0),Some(out.0@)),
        super::minimum_claim(old(readers)@.remove(out.0@.0),final(readers)@,out.1),
        out.1.is_some() ==> out.0@.0<out.1.unwrap().0,
        action.ensures((out.0@.1,),out.3),
        match writer {
            None=>out.2.is_none(),
            Some(w)=>out.2.is_some() && action.ensures((w,),out.2.unwrap()),
        },
{
    let before=fifo.len();
    let sent=payload_transfer::send(fifo,false,limit,value);
    assert(sent.is_ok());
    let pair=supply(readers,false,before,limit,Ghost(selected)).unwrap();
    let (id,stale)=pair;
    let ghost detached=readers@;
    let ghost pending=selected.insert(id);
    assert(detached==old(readers)@.remove(id));
    assert forall|j:u128| #[trigger] detached.dom().contains(j) implies !pending.contains(j) by {
        assert(old(readers)@.dom().contains(j));
    }
    let mut ticket=Some(id);
    let (retired,forward)=super::leave(readers,false,fifo.len(),limit,&mut ticket,
        Ghost(id),Ghost(pending));
    assert(retired.is_none());
    assert(super::minimum_claim(detached,readers@,forward));
    if let Some((k,_))=&forward {
        assert(*k!=id);
        assert(old(readers)@.contains_key(*k));
        assert(id < *k);
    }
    let (a,b)=super::wake_pair::deliver(writer,Some(stale),action);
    (Ghost(pair),forward,a,b.unwrap())
}

// A successful selected reader consumes exactly the head and returns the new
// observer unused. Both queues use the same occupancy under the lock.
fn pop<T,W>(fifo:&mut VecDeque<T>,limit:usize,readers:&mut BTreeMap<u128,W>,
    writers:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,wake:W,
    older:usize,reserved:usize,left:u32,Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(T,Option<W>,Option<(u128,W)>,Option<(u128,W)>,u32,Ghost<Set<u128>>))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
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
        out.4+1==left,out.5@==overdue.remove(old(ticket).unwrap()),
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
    let ghost live=readers@.dom().union(r);
    assert(live.difference(readers@.dom()) =~= r);
    let turn=tracked_poll(readers,next,ticket,wake,used,false,reserved,older,left,
        Ghost(live),Ghost(overdue),Ghost(false));
    assert(turn.2);
    let value=payload_transfer::receive(fifo,false).unwrap();
    let reader=finish_turn(readers,false,used,limit,id,Ghost(r));
    let writer=supply(writers,true,used,limit,Ghost(w));
    (value,turn.3,reader,writer,turn.0,turn.5)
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
        super::claim_if(old(writers)@,final(writers)@,result.1,result.0 && old(fifo)@.len()==limit),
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

// Returning a selected callback moves its key from waiting to selected.
// Neither a fresh live key nor a duplicate obligation may appear.
proof fn selection_boundary<W>(before:Map<u128,W>,after:Map<u128,W>,
    selected:Set<u128>,picked:Option<(u128,W)>,writer:bool,used:usize,limit:usize)
    requires used<=limit,update(before,after,selected,picked,writer,used,limit),
        forall|j:u128| #[trigger] before.dom().contains(j) ==> !selected.contains(j),
    ensures ({
        let next=match picked {Some((id,_))=>selected.insert(id),None=>selected};
        state(after,next,writer,used,limit)
            && after.dom().union(next)==before.dom().union(selected)
            && next.len()==selected.len()+(if picked.is_some() {1nat} else {0nat})
    }),
{
    if let Some((id,_))=picked {
        assert(before.dom().contains(id));
        assert(!selected.contains(id));
        let next=selected.insert(id);
        assert forall|j:u128| #[trigger] after.dom().contains(j) implies !next.contains(j) by {
            assert(before.dom().contains(j));
            assert(j!=id);
        }
        assert(after.dom().union(next) =~= before.dom().union(selected));
    }
}

// Open-queue nonblocking send. The input is returned intact on rejection,
// even when physical space exists but is reserved for older senders.
fn direct_send<T,W>(fifo:&mut VecDeque<T>,limit:usize,value:T,reserved:usize,
    readers:&mut BTreeMap<u128,W>,Ghost(r):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Result<(),T>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),old(fifo)@.len()<=limit,reserved==overdue.len(),
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(readers)),out.0.is_ok()==(old(fifo)@.len()+overdue.len()<limit),
        super::claim_if(old(readers)@,final(readers)@,out.1,out.0.is_ok()),
        update(old(readers)@,final(readers)@,r,out.1,false,final(fifo)@.len() as usize,limit),
        if out.0.is_ok() {
            final(fifo)@==old(fifo)@.push(value) && final(fifo)@.len()+overdue.len()<=limit
        } else {
            out.0==Err::<(),T>(value) && final(fifo)@==old(fifo)@
                && out.1.is_none() && final(readers)@==old(readers)@
        },
{
    let used=fifo.len();
    let free=unreserved(limit-used,reserved);
    let value=match payload_transfer::admit_input(false,free,value) {
        Ok(v)=>v,
        Err(payload_transfer::TrySendError::Full(v))=>return (Err(v),None),
        Err(payload_transfer::TrySendError::Closed(v))=>{assert(false);return (Err(v),None);}
    };
    let sent=payload_transfer::send(fifo,false,limit,value);
    let reader=supply(readers,false,used,limit,Ghost(r));
    (sent,reader)
}

// The internal converter is callable only when a unit belongs to this
// input. Rejection therefore cannot require even a well-defined builder.
// Its contract is about its return value. Unwind and reentry while the
// mutex is held remain outside this transaction.
fn try_build<P,T,W,F:FnOnce(P)->T>(
    fifo:&mut VecDeque<T>,limit:usize,closed:bool,input:P,build:F,reserved:usize,
    readers:&mut BTreeMap<u128,W>,Ghost(r):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Result<(),payload_transfer::TrySendError<P>>,Option<(u128,W)>))
    requires btree_map_wf(old(readers)),old(fifo)@.len()<=limit,reserved==overdue.len(),
        !closed ==> state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        !closed && old(fifo)@.len()+overdue.len()<limit ==> build.requires((input,)),
    ensures btree_map_wf(final(readers)),
        super::claim_if(old(readers)@,final(readers)@,out.1,out.0.is_ok()),
        out.0.is_ok()==(!closed && old(fifo)@.len()+overdue.len()<limit),
        if out.0.is_ok() {
            let k=old(fifo)@.len() as int;
            &&& final(fifo)@.len()==k+1
            &&& final(fifo)@==old(fifo)@.push(final(fifo)@[k])
            &&& build.ensures((input,),final(fifo)@[k])
            &&& update(old(readers)@,final(readers)@,r,out.1,false,final(fifo)@.len() as usize,limit)
        } else {
            &&& final(fifo)@==old(fifo)@ && final(readers)@==old(readers)@ && out.1.is_none()
            &&& out.0==Err::<(),_>(if closed {payload_transfer::TrySendError::Closed(input)}
                else {payload_transfer::TrySendError::Full(input)})
        },
{
    let used=fifo.len();
    let available=limit-used;
    let free=unreserved(available,reserved);
    let input=match payload_transfer::admit_input(closed,free,input) {
        Ok(v)=>v,
        Err(e)=>return (Err(e),None),
    };
    let value=build(input);
    let sent=payload_transfer::send(fifo,false,limit,value);
    assert(sent.is_ok());
    assert(fifo@[used as int]==value);
    let reader=supply(readers,false,used,limit,Ghost(r));
    (Ok(()),reader)
}

// The queued path may observe newly available space before it has
// registered. Production passes waited=true on this path too, so a fresh
// grant can select a writer even though it did not consume a selection.
fn fresh_handoff<W>(writers:&mut BTreeMap<u128,W>,used:usize,limit:usize,
    Ghost(w):Ghost<Set<u128>>)->(out:Option<(u128,W)>)
    requires btree_map_wf(old(writers)),used<limit,
        state(old(writers)@,w,true,used,limit),
    ensures btree_map_wf(final(writers)),
        super::claim_if(old(writers)@,final(writers)@,out,used+1<limit),
        update(old(writers)@,final(writers)@,w,out,true,(used+1) as usize,limit),
{
    if super::pass_writer(true,used+1,limit) {
        assert(covers(writers@.dom(),w,0));
        super::select_retry(writers,Ghost(w),Ghost(0nat))
    } else {None}
}

// An unselected or selected sender retains both the input and the
// uncalled converter across deferral or retry. Closure consumes only
// the input and returns it unchanged to the sender.
fn poll_build<P,T,W,F:FnOnce(P)->T>(
    fifo:&mut VecDeque<T>,limit:usize,closed:bool,input:&mut Option<P>,build:&mut Option<F>,
    readers:&mut BTreeMap<u128,W>,writers:&mut BTreeMap<u128,W>,next:&mut u128,
    ticket:&mut Option<u128>,wake:W,older:usize,reserved:usize,left:u32,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(r):Ghost<Set<u128>>,Ghost(w):Ghost<Set<u128>>)
    ->(out:(Option<Result<(),P>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>,u32))
    requires btree_map_wf(old(readers)),btree_map_wf(old(writers)),
        old(input).is_some(),old(build).is_some(),old(fifo)@.len()<=limit,
        old(ticket).is_some() ==> old(writers)@.dom().union(w).contains(old(ticket).unwrap()),
        old(ticket).is_none() ==> *old(next)<u128::MAX,
        live_ok(old(writers)@,old(writers)@.dom().union(w),*old(next)),
        overdue.subset_of(old(writers)@.dom().union(w)),reserved==overdue.len(),
        old(ticket).is_some() ==> older==reserved_before(overdue,old(ticket).unwrap()).len(),
        state(old(readers)@,r,false,old(fifo)@.len() as usize,limit),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
        !closed && left>0 && entitled(old(writers)@,*old(ticket),
            (limit-old(fifo)@.len()) as usize,closed,overdue) ==>
            old(build).unwrap().requires((old(input).unwrap(),)),
    ensures btree_map_wf(final(readers)),btree_map_wf(final(writers)),
        out.0.is_some()==(left>0 && entitled(old(writers)@,*old(ticket),
            (limit-old(fifo)@.len()) as usize,closed,overdue)),
        out.4+(if out.0.is_some() {1int} else {0int})==left,
        if out.0.is_none() {
            &&& *final(input)==*old(input) && *final(build)==*old(build)
            &&& old(ticket).is_some() ==> *final(ticket)==*old(ticket)
            &&& final(ticket).is_none() ==> left==0 && old(ticket).is_none()
            &&& final(fifo)@==old(fifo)@ && final(readers)@==old(readers)@
        } else if closed {
            &&& out.0==Some(Err::<(),_>(old(input).unwrap()))
            &&& final(input).is_none() && final(ticket).is_none() && *final(build)==*old(build)
            &&& final(fifo)@==old(fifo)@ && final(readers)@==old(readers)@
        } else {
            let k=old(fifo)@.len() as int;
            &&& out.0==Some(Ok::<(),P>(()))
            &&& final(ticket).is_none() && final(input).is_none() && final(build).is_none()
            &&& final(fifo)@.len()==k+1 && final(fifo)@==old(fifo)@.push(final(fifo)@[k])
            &&& old(build).unwrap().ensures((old(input).unwrap(),),final(fifo)@[k])
            &&& super::minimum_claim(old(readers)@,final(readers)@,out.2)
            &&& super::claim_if(old(writers)@,final(writers)@,out.3,final(fifo)@.len()<limit)
            &&& update(old(readers)@,final(readers)@,r,out.2,false,final(fifo)@.len() as usize,limit)
            &&& update(old(writers)@,final(writers)@,remove_ticket(w,*old(ticket)),out.3,
                true,final(fifo)@.len() as usize,limit)
        },
{
    let used=fifo.len();
    let prior=*ticket;
    let ghost live=writers@.dom().union(w);
    assert(live.difference(writers@.dom()) =~= w);
    let turn=tracked_poll(writers,next,ticket,wake,limit-used,closed,reserved,older,left,
        Ghost(live),Ghost(overdue),Ghost(true));
    if !turn.2 {
        return (None,turn.3,None,turn.4,turn.0);
    }
    let item=input.take().unwrap();
    if closed {return (Some(Err(item)),turn.3,None,None,turn.0);}
    let convert=build.take().unwrap();
    let value=convert(item);
    let result=payload_transfer::send(fifo,false,limit,value);
    assert(result.is_ok());
    assert(fifo@[used as int]==value);
    let reader=supply(readers,false,used,limit,Ghost(r));
    let writer=match prior {
        Some(id)=>{
            assert(w.contains(id));
            finish_turn(writers,true,used,limit,id,Ghost(w))
        },
        None=>fresh_handoff(writers,used,limit,Ghost(w)),
    };
    (Some(Ok(())),turn.3,reader,writer,turn.0)
}

// Open-queue nonblocking receive. A successful dequeue leaves all
// overdue reservations backed by actual payloads.
fn direct_receive<T,W>(fifo:&mut VecDeque<T>,limit:usize,reserved:usize,
    writers:&mut BTreeMap<u128,W>,Ghost(w):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>)
    ->(out:(Option<T>,Option<(u128,W)>))
    requires btree_map_wf(old(writers)),old(fifo)@.len()<=limit,reserved==overdue.len(),
        state(old(writers)@,w,true,old(fifo)@.len() as usize,limit),
    ensures btree_map_wf(final(writers)),out.0.is_some()==(old(fifo)@.len()>overdue.len()),
        super::claim_if(old(writers)@,final(writers)@,out.1,out.0.is_some() && old(fifo)@.len()==limit),
        update(old(writers)@,final(writers)@,w,out.1,true,final(fifo)@.len() as usize,limit),
        if out.0.is_some() {
            out.0==Some(old(fifo)@[0]) && final(fifo)@==old(fifo)@.subrange(1,old(fifo)@.len() as int)
                && final(fifo)@.len()>=overdue.len()
        } else {
            final(fifo)@==old(fifo)@ && out.1.is_none() && final(writers)@==old(writers)@
        },
{
    let used=fifo.len();
    let free=unreserved(used,reserved);
    if !payload_transfer::permit_read(false,free) {return (None,None);}
    let item=payload_transfer::receive(fifo,false);
    let writer=supply(writers,true,used,limit,Ghost(w));
    (item,writer)
}

spec fn entitled<W>(waiting:Map<u128,W>,ticket:Option<u128>,available:usize,
    closed:bool,overdue:Set<u128>)->bool {
    match ticket {
        None=>closed || available>overdue.len(),
        Some(id)=>!waiting.contains_key(id) && (closed || available>reserved_before(overdue,id).len()),
    }
}

// Read-only exhausted-path preview. The caller holds the same channel
// lock until it defers or runs the corresponding registration update.
fn grantable<W>(waiting:&BTreeMap<u128,W>,ticket:Option<u128>,available:usize,
    closed:bool,reserved:usize,older:usize,Ghost(overdue):Ghost<Set<u128>>)->(out:bool)
    requires btree_map_wf(waiting),reserved==overdue.len(),
        ticket.is_some() ==> older==reserved_before(overdue,ticket.unwrap()).len(),
    ensures out==entitled(waiting@,ticket,available,closed,overdue),
{
    match ticket {
        None=>closed || unreserved(available,reserved)>0,
        Some(id)=>!waiting.contains_key(&id) && (closed || admits(available,older)),
    }
}

// Admission may install the caller and forward an older peer in the
// same poll. Keep the intermediate map so each move has one owner.
spec fn poll_change<W>(before:Map<u128,W>,after:Map<u128,W>,key:Option<u128>,
    supplied:W,retired:Option<W>,forward:Option<(u128,W)>)->bool {
    match key {
        None=>after==before && retired==Some(supplied) && forward.is_none(),
        Some(id)=>{
            let middle=before.insert(id,supplied);
            &&& watch_change(before,middle,key,Some(supplied),retired,None)
            &&& removal(middle,after,forward)
            &&& forward.is_some() ==> !before.contains_key(id) && forward.unwrap().0<id
        },
    }
}

// A deferred grant does not withdraw its ticket. An exhausted attempt
// which would block instead installs the latest observer, even when it
// must restore a selected key and forward another owner's callback.
fn budget_poll<W>(waiting:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
    wake:W,available:usize,closed:bool,reserved:usize,older:usize,left:u32,
    Ghost(overdue):Ghost<Set<u128>>,Ghost(selected):Ghost<Set<u128>>,Ghost(writer):Ghost<bool>)
    ->(out:(u32,bool,bool,Option<W>,Option<(u128,W)>,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),fresh(old(waiting)@,*old(next)),
        old(ticket).is_none() ==> *old(next)<u128::MAX,
        old(ticket).is_some() ==> older==reserved_before(overdue,old(ticket).unwrap()).len(),
        reserved==overdue.len(),
        old(ticket).is_some() && !old(waiting)@.contains_key(old(ticket).unwrap())
            ==> selected.contains(old(ticket).unwrap()),
        forall|j:u128| #[trigger] old(waiting)@.dom().contains(j) ==> !selected.contains(j),
        forall|j:u128| #[trigger] selected.contains(j) ==> j < *old(next),
        overdue.subset_of(old(waiting)@.dom().union(selected)),
        covers(old(waiting)@.dom(),selected,demand(writer,available as nat)),
    ensures btree_map_wf(final(waiting)),
        old(ticket).is_some() && !old(waiting)@.contains_key(old(ticket).unwrap())
            && !out.1 && !out.2 ==> ({
                let id=old(ticket).unwrap();
                &&& *final(ticket)==Some(id)
                &&& out.4.is_some()==(available>0 && super::earlier(old(waiting)@.dom(),id))
                &&& out.5@==overdue.insert(id)
            }),
        poll_change(old(waiting)@,final(waiting)@,if out.1 || out.2 {None} else {*final(ticket)},
            wake,out.3,out.4),
        out.1==(left==0 && entitled(old(waiting)@,*old(ticket),available,closed,overdue)),
        out.2==(left>0 && entitled(old(waiting)@,*old(ticket),available,closed,overdue)),
        out.0+(if out.2 {1int} else {0int})==left,
        out.1 ==> *final(ticket)==*old(ticket) && final(waiting)@==old(waiting)@
            && *final(next)==*old(next) && out.3==Some(wake) && out.4.is_none(),
        out.2 ==> final(ticket).is_none() && final(waiting)@==old(waiting)@
            && out.3==Some(wake) && out.4.is_none(),
        !out.1 && !out.2 ==> final(ticket).is_some()
            && final(waiting)@.contains_key(final(ticket).unwrap())
            && final(waiting)@[final(ticket).unwrap()]==wake,
        old(ticket).is_some() && !out.2 ==> *final(ticket)==*old(ticket),
        old(ticket).is_some() && old(waiting)@.contains_key(old(ticket).unwrap()) ==>
            out.3==Some(old(waiting)@[old(ticket).unwrap()]),
        *final(next)==if old(ticket).is_none() && !out.1 && !out.2 {*old(next)+1} else {*old(next) as int},
        !out.1 && !out.2 ==> ({
            let id=final(ticket).unwrap();
            let updated=old(waiting)@.insert(id,wake);
            &&& id==if old(ticket).is_some() {old(ticket).unwrap()} else {*old(next)}
            &&& match out.4 {
                None=>final(waiting)@==updated,
                Some((k,w))=>k<id && old(waiting)@.contains_key(k) && old(waiting)@[k]==w
                    && final(waiting)@==updated.remove(k),
            }
        }),
        !out.2 ==> ({
            let kept=if out.1 {selected} else {remove_ticket(selected,*old(ticket))};
            covers(final(waiting)@.dom(),match out.4 {
                None=>kept,Some((k,_))=>kept.insert(k),
            },demand(writer,available as nat))
        }),
        out.5@==if out.2 {remove_ticket(overdue,*old(ticket))}
            else if !out.1 && old(ticket).is_some() && !old(waiting)@.contains_key(old(ticket).unwrap()) {
                overdue.insert(old(ticket).unwrap())
            } else {overdue},
{
    let ghost prior=*ticket;
    if left==0 && grantable(waiting,*ticket,available,closed,reserved,older,Ghost(overdue)) {
        return (left,true,false,Some(wake),None,Ghost(overdue));
    }
    let ready=match *ticket {
        None=>closed || unreserved(available,reserved)>0,
        Some(id)=>{
            if waiting.contains_key(&id) {false}
            else if closed || admits(available,older) {true}
            else {
                let (forward,marked)=super::covered_retry(waiting,id,wake,available,
                    Ghost(overdue),Ghost(selected),Ghost(writer));
                proof {
                    let middle=old(waiting)@.insert(id,wake);
                    if let Some((k,_))=forward {
                        assert forall|j:u128| #[trigger] middle.contains_key(j) implies k<=j by {
                            if j!=id {assert(old(waiting)@.contains_key(j));}
                        }
                    }
                    assert(removal(middle,waiting@,forward));
                }
                return (left,false,false,None,forward,marked);
            }
        },
    };
    let (granted,retired)=poll_retry(waiting,next,ticket,wake,ready);
    if !granted {
        proof {
            let keys=old(waiting)@.dom();
            if prior.is_none() {
                let id=*old(next);
                assert(!old(waiting)@.contains_key(id));
                assert forall|j:u128| #[trigger] overdue.contains(j) implies j<id by {
                    if !selected.contains(j) {assert(old(waiting)@.contains_key(j));}
                }
                assert(reserved_before(overdue,id) =~= overdue);
                join_waiting(keys,selected,overdue,id,demand(writer,available as nat));
                assert(waiting@.dom() =~= keys.insert(id));
            } else {
                assert(keys.contains(prior.unwrap()));
                assert(selected.remove(prior.unwrap()) =~= selected);
                assert(waiting@.dom() =~= keys);
            }
        }
    }
    let remaining=if granted {super::quota::charge(left).0} else {left};
    let ghost now=if granted {remove_ticket(overdue,prior)} else {overdue};
    (remaining,false,granted,retired,None,Ghost(now))
}

// Project executable admission onto the live and selected sets used by
// fair_queue.rs. A selected peer cannot be silently reinstalled by an
// unrelated registration, including after the ticket counter advances.
fn tracked_poll<W>(waiting:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
    wake:W,available:usize,closed:bool,reserved:usize,older:usize,left:u32,
    Ghost(live):Ghost<Set<u128>>,Ghost(overdue):Ghost<Set<u128>>,Ghost(writer):Ghost<bool>)
    ->(out:(u32,bool,bool,Option<W>,Option<(u128,W)>,Ghost<Set<u128>>))
    requires btree_map_wf(old(waiting)),live_ok(old(waiting)@,live,*old(next)),
        overdue.subset_of(live),reserved==overdue.len(),
        covers(old(waiting)@.dom(),live.difference(old(waiting)@.dom()),demand(writer,available as nat)),
        old(ticket).is_none() ==> *old(next)<u128::MAX,
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap())
            && older==reserved_before(overdue,old(ticket).unwrap()).len(),
    ensures btree_map_wf(final(waiting)),
        old(ticket).is_some() && !old(waiting)@.contains_key(old(ticket).unwrap())
            && !out.1 && !out.2 ==> ({
                let id=old(ticket).unwrap();
                &&& *final(ticket)==Some(id)
                &&& out.4.is_some()==(available>0 && super::earlier(old(waiting)@.dom(),id))
                &&& out.5@==overdue.insert(id)
            }),
        poll_change(old(waiting)@,final(waiting)@,if out.1 || out.2 {None} else {*final(ticket)},
            wake,out.3,out.4),
        out.1==(left==0 && entitled(old(waiting)@,*old(ticket),available,closed,overdue)),
        out.2==(left>0 && entitled(old(waiting)@,*old(ticket),available,closed,overdue)),
        out.0+(if out.2 {1int} else {0int})==left,
        old(ticket).is_some() && !out.2 ==> *final(ticket)==*old(ticket),
        out.1 ==> *final(ticket)==*old(ticket),
        !out.1 && !out.2 ==> final(ticket).is_some(),
        out.2 ==> final(ticket).is_none() && final(waiting)@==old(waiting)@
            && *final(next)==*old(next) && out.3==Some(wake) && out.4.is_none()
            && out.5@==remove_ticket(overdue,*old(ticket)),
        ({
            let now=add_ticket(remove_ticket(live,*old(ticket)),*final(ticket));
            let selected=live.difference(old(waiting)@.dom());
            let after=now.difference(final(waiting)@.dom());
            let kept=if out.1 {selected} else {remove_ticket(selected,*old(ticket))};
            &&& live_ok(final(waiting)@,now,*final(next))
            &&& !out.2 ==> covers(final(waiting)@.dom(),after,demand(writer,available as nat))
            &&& out.5@.subset_of(now)
            &&& remove_ticket(overdue,*old(ticket)).subset_of(out.5@)
            &&& after==match out.4 {None=>kept,Some((k,_))=>kept.insert(k)}
            &&& out.1 ==> now==live && after==selected && out.5@==overdue
            &&& old(ticket).is_some() && selected.contains(old(ticket).unwrap()) && !out.1 && !out.2 ==>
                out.5@.contains(old(ticket).unwrap()) && !after.contains(old(ticket).unwrap())
        }),
{
    assert(fresh(waiting@,*next));
    let ghost prior_selected=live.difference(waiting@.dom());
    assert(waiting@.dom().union(prior_selected) =~= live);
    assert forall|j:u128| #[trigger] prior_selected.contains(j) implies j<*next by {
        assert(live.contains(j));
    }
    let out=budget_poll(waiting,next,ticket,wake,available,closed,reserved,older,left,
        Ghost(overdue),Ghost(prior_selected),Ghost(writer));
    proof {
        let now=add_ticket(remove_ticket(live,*old(ticket)),*ticket);
        let selected=live.difference(old(waiting)@.dom());
        let kept=if out.1 {selected} else {remove_ticket(selected,*old(ticket))};
        if old(ticket).is_some() {
            if out.2 {assert(!old(waiting)@.contains_key(old(ticket).unwrap()));}
            else {assert(now =~= live);}
        } else {
            assert(!live.contains(*old(next)));
        }
        assert(waiting@.dom().subset_of(now));
        assert(out.5@.subset_of(now));
        match out.4 {
            None=>{assert(now.difference(waiting@.dom()) =~= kept);},
            Some((k,_))=>{assert(now.difference(waiting@.dom()) =~= kept.insert(k));},
        }
    }
    out
}
}
}

// Expand the second set of shared macros only after the nested client.
include!("fair_channel.rs");

#[path = "../src/channel/retry_charge.rs"]
mod retry_charge;

// Priority and mailbox use listeners that may be detached before their
// first poll. Polling a stale listener then starting another attempt must
// make progress even though no payload transfer committed.
verus! {
fn retry_observation(first:bool,ready:bool,left:u32)->(out:(bool,u32))
    ensures !out.0,
        if first && ready && left>0 {out.1+1==left} else {out.1==left},
{
    let mut immediate=first;
    let debit=retry_charge::observe(&mut immediate,ready);
    let after=if debit {quota::charge(left).0} else {left};
    (immediate,after)
}

fn resume_listener(first:u32,resumed:u32)->(out:u32)
    ensures out==resumed,
{
    let (next,kept)=retry_observation(true,false,first);
    assert(kept==first);
    retry_observation(next,true,resumed).1
}

// Repeated refreshes of one suspended listener, with independent
// balances from the scheduler on every repoll, pay no retry debit.
fn suspended_prefix(polls:&[u32],resumed:u32)->(out:u32)
    requires polls.len()>0,
    ensures out==resumed,
{
    let mut first=true;
    let mut i=0usize;
    while i<polls.len()
        invariant i<=polls.len(),first==(i==0),polls.len()>0,
        decreases polls.len()-i,
    {
        let (next,kept)=retry_observation(first,false,polls[i]);
        assert(kept==polls[i as int]);
        first=next;
        i+=1;
    }
    retry_observation(first,true,resumed).1
}

// The schedule is an arbitrary finite prefix of attempted waits. On
// each immediately ready pass, reentry may consume some or all of the
// remaining quota. A pending poll ends this turn. A fresh retry cannot
// start with zero quota. This bound is independent of the prefix length.
fn retry_prefix(first_ready:&[bool],reentrant:&[u32],start:u32)->(out:(usize,u32,bool))
    requires first_ready.len()==reentrant.len(),
    ensures out.0<=first_ready.len(),out.0+out.1<=start,
        out.0<first_ready.len() ==> out.1==0 || out.2,
        out.2 ==> out.0<first_ready.len() && !first_ready@[out.0 as int],
        forall|k:int| #![trigger first_ready@[k]] 0<=k<out.0 ==> first_ready@[k],
{
    let mut i=0usize;
    let mut left=start;
    while i<first_ready.len() && left>0
        invariant i<=first_ready.len(),first_ready.len()==reentrant.len(),i+left<=start,
            forall|k:int| #![trigger first_ready@[k]] 0<=k<i ==> first_ready@[k],
        decreases first_ready.len()-i,
    {
        let observed=reentrant[i];
        let balance=if observed<left {observed} else {left};
        let ready=first_ready[i];
        let (_,remaining)=retry_observation(true,ready,balance);
        if !ready {return (i,remaining,true);}
        assert(remaining<left);
        left=remaining;
        i+=1;
    }
    (i,left,false)
}
}
