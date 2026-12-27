// Physical mark-word operations and the second inspection in Marks::retire.
mod marks {
use super::*;
use vstd::thread_view::{ViewSeen,ReleaseViewSeen};
verus! {
spec fn set_order()->Ordering {
    if cfg!(marks_set_relaxed) {Ordering::Relaxed} else {Ordering::Release}
}
fn set(a:&PAtomicWeakU64,bit:u64,Tracked(p):Tracked<&mut AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Ghost<Rmw<u64>>)
    requires a.loc()==old(p).loc(),
    ensures valid(out@),out@.before==*old(p),out@.after==*final(p),
        out@.start==old(vs)@,out@.end==final(vs)@,out@.order==set_order(),
        out@.next==out@.previous|bit,
{
    let tracked rel=ReleaseViewSeen::new();
    let order=if cfg!(marks_set_relaxed) {Ordering::Relaxed} else {Ordering::Release};
    let (prior,Tracked(acq),Ghost(op))=a.fetch_or(bit,order,Tracked(&mut *vs),Tracked(rel),Tracked(&mut *p));
    let ghost event=Rmw{before:*old(p),after:*p,start:old(vs)@,end:vs@,release:rel@,acquire:acq@,
        previous:prior,next:prior|bit,op,order};
    Ghost(event)
}

spec fn clear_order()->Ordering {
    if cfg!(marks_clear_release) {Ordering::Release} else {Ordering::AcqRel}
}
fn clear(a:&PAtomicWeakU64,bit:u64,Tracked(p):Tracked<&mut AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Ghost<Rmw<u64>>)
    requires a.loc()==old(p).loc(),
    ensures valid(out@),out@.before==*old(p),out@.after==*final(p),
        out@.start==old(vs)@,out@.end==final(vs)@,out@.order==clear_order(),
        out@.next==out@.previous & !bit,
{
    let tracked rel=ReleaseViewSeen::new();
    let order=if cfg!(marks_clear_release) {Ordering::Release} else {Ordering::AcqRel};
    let (prior,Tracked(acq),Ghost(op))=a.fetch_and(!bit,order,Tracked(&mut *vs),Tracked(rel),Tracked(&mut *p));
    let ghost event=Rmw{before:*old(p),after:*p,start:old(vs)@,end:vs@,release:rel@,acquire:acq@,
        previous:prior,next:prior & !bit,op,order};
    Ghost(event)
}

// A producer may be one of many idempotent ORs. Other queues can set
// or retire unrelated bits in the same word before this clear.
proof fn erased(events:Seq<Rmw<u64>>,publish:int,retire:int,arrival:ThreadView)
    requires chain(events,publish,retire),publish<retire,
        events[publish].order==set_order(),events[retire].order==clear_order(),
        events[publish].start.contains(arrival),
    ensures events[retire].end.contains(arrival),
{
    assert(sends(events[publish]));
    assert(receives(events[retire]));
    visible(events,publish,retire);
    ThreadView::contains_trans(events[retire].end,events[publish].start,arrival);
}

// A later notification persists up to a clear of this same bit.
spec fn preserves(e:Rmw<u64>,bit:u64)->bool {
    (e.previous & bit)==bit ==> (e.next & bit)==bit
}
proof fn neighbor(e:Rmw<u64>,bit:u64,other:u64)
    requires e.next==e.previous|other || (e.next==e.previous & !other && (bit & other)==0),
    ensures preserves(e,bit),
{
    let x=e.previous;
    assert((x & bit)==bit ==> ((x|other) & bit)==bit) by(bit_vector);
    assert((x & bit)==bit && (bit & other)==0u64 ==> ((x & !other) & bit)==bit) by(bit_vector);
}
proof fn pending(events:Seq<Rmw<u64>>,publish:int,last:int,bit:u64)
    requires chain(events,publish,last),events[publish].next==events[publish].previous|bit,
        forall|k:int|publish<k<=last ==> preserves(#[trigger] events[k],bit),
    ensures (events[last].next & bit)==bit,
    decreases last-publish,
{
    reveal(linked);
    if publish==last {
        let word=events[publish].previous;
        assert(((word|bit)&bit)==bit) by(bit_vector);
    } else {
        pending(events,publish,last-1,bit);
        link(events[last-1],events[last]);
        assert(preserves(events[last],bit));
    }
}

// The owner's next queue read cannot precede an erased publication.
// A later removal may legitimately make the queue empty again.
fn recheck(queue:&PAtomicWeakU64,Tracked(p):Tracked<&AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(put):Ghost<Rmw<u64>>,
    Ghost(events):Ghost<Seq<Rmw<u64>>>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)
    ->(out:(u64,Ghost<nat>))
    requires queue.loc()==p.loc(),valid(put),put.order==Ordering::AcqRel,
        put.after.loc()==p.loc(),chain(events,i,j),i<j,
        events[i].order==set_order(),events[j].order==clear_order(),
        events[i].start.contains(put.end),old(vs)@.contains(events[j].end),
    ensures out.1@>=put.op.load_timestamp+1,
        p.hist().get(out.1@).is_some(),p.hist().get(out.1@).unwrap().0==out.0,
        *p==put.after && p.hist().is_max_timestamp(put.op.load_timestamp+1) ==> out.0==put.next,
{
    proof {
        erased(events,i,j,put.end);
        ThreadView::contains_trans(vs@,events[j].end,put.end);
        p.get_timestamp_loc(put.after,put.end);
        p.get_timestamp_monotonic(vs@,put.end);
        assert(p.get_timestamp(vs@).is_some());
        assert(p.get_timestamp(vs@).unwrap()>=put.op.load_timestamp+1);
    }
    let (word,_,Ghost(ld))=queue.load(Ordering::Acquire,Tracked(&mut *vs),Tracked(p));
    proof {
        assert(p.hist().contains_timestamp(ld.timestamp));
        assert(p.hist().get(ld.timestamp)==Some((word,ld.message_view)));
        assert(put.after.hist().get(put.op.load_timestamp+1)==Some((put.next,put.op.store_message_view)));
    }
    (word,Ghost(ld.timestamp))
}
}
}
