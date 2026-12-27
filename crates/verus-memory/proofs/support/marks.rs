// Physical mark-word operations and the second inspection in Marks::retire.
mod marks {
use super::*;
use vstd::bytes::{spec_u64_to_le_bytes,spec_u64_to_le_bytes_to_open};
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
    ensures out.1@>=put.op.load_timestamp+1,final(vs)@.contains(old(vs)@),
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

spec fn occupied(word:u64)->bool {
    (spec_u64_to_le_bytes(word)[7] & 7u8)!=0
}

fn repair(queue:&PAtomicWeakU64,marks:&PAtomicWeakU64,bit:u64,
    Tracked(p):Tracked<&AtomicPointsTo<u64>>,Tracked(m):Tracked<&mut AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(put):Ghost<Rmw<u64>>,
    Ghost(events):Ghost<Seq<Rmw<u64>>>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)
    ->(out:(bool,Ghost<Option<Rmw<u64>>>))
    requires queue.loc()==p.loc(),marks.loc()==old(m).loc(),valid(put),put.order==Ordering::AcqRel,
        put.after==*p,p.hist().is_max_timestamp(put.op.load_timestamp+1),
        chain(events,i,j),i<j,events[i].order==set_order(),events[j].order==clear_order(),
        events[i].start.contains(put.end),old(vs)@.contains(events[j].end),
        events[j].after.loc()==old(m).loc(),
    ensures out.0==occupied(put.next),
        match out.1@ {
            None=>!out.0 && *final(m)==*old(m),
            Some(e)=>out.0 && valid(e) && e.before==*old(m) && e.after==*final(m)
                && e.order==set_order() && (e.next & bit)==bit && e.start.contains(put.end),
        },
{
    let ghost initial=vs@;
    let (word,_)=recheck(queue,Tracked(p),Tracked(&mut *vs),Ghost(put),Ghost(events),Ghost(i),Ghost(j));
    proof {
        spec_u64_to_le_bytes_to_open(word);
        assert(spec_u64_to_le_bytes(word)[7]==((word>>56)&255) as u8);
    }
    let high=(word>>56)&255;
    assert(high<=255u64) by(bit_vector) requires high==((word>>56)&255u64);
    let header=high as u8;
    if header & 7 == 0 {return (false,Ghost(None));}
    proof {
        erased(events,i,j,put.end);
        ThreadView::contains_trans(initial,events[j].end,put.end);
        ThreadView::contains_trans(vs@,initial,put.end);
    }
    let Ghost(e)=set(marks,bit,Tracked(m),Tracked(vs));
    proof {
        let prior=e.previous;
        assert(((prior|bit)&bit)==bit) by(bit_vector);
    }
    (true,Ghost(Some(e)))
}

proof fn retained(events:Seq<Rmw<u64>>,i:int,j:int,bit:u64,t:nat,v:u64,msg:ThreadView)
    requires chain(events,i,j),events[i].order==set_order(),events[i].next==events[i].previous|bit,
        forall|k:int|i<k<=j ==> preserves(#[trigger] events[k],bit),
        events[i].before.hist().is_max_timestamp(events[i].op.load_timestamp),
        events[i].op.load_timestamp<t,events[j].after.hist().get(t)==Some((v,msg)),
    ensures (v & bit)==bit,msg.contains(events[i].start),
    decreases j-i,
{
    reveal(linked);
    let c=events[j];
    let time=c.op.load_timestamp+1;
    assert(c.after.hist().contains_timestamp(t));
    history_insert_contains_timestamp_cases(c.before.hist(),time,c.next,c.op.store_message_view,t);
    if t==time {
        pending(events,i,j,bit);
        carries(events,i,j);
        assert(c.after.hist().get(time)==Some((c.next,c.op.store_message_view)));
    } else {
        assert(i<j);
        assert(events[j-1].after.hist().get(t)==Some((v,msg)));
        retained(events,i,j-1,bit,t,v,msg);
    }
}

// A scanner may read an older word. Once it reaches the publication,
// every later image up to retirement carries the producer's view.
fn inspect_mark(a:&PAtomicWeakU64,Tracked(p):Tracked<&AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(events):Ghost<Seq<Rmw<u64>>>,
    Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,bit:u64)->(out:(u64,Ghost<nat>))
    requires a.loc()==p.loc(),chain(events,i,j),events[j].after==*p,
        events[i].order==set_order(),events[i].next==events[i].previous|bit,
        forall|k:int|i<k<=j ==> preserves(#[trigger] events[k],bit),
        events[i].before.hist().is_max_timestamp(events[i].op.load_timestamp),
    ensures events[i].op.load_timestamp<out.1@ ==> (out.0 & bit)==bit
                && final(vs)@.contains(events[i].start),
        (out.0 & bit)!=bit ==> out.1@<=events[i].op.load_timestamp,
        p.get_timestamp(old(vs)@).is_some() ==> out.1@>=p.get_timestamp(old(vs)@).unwrap(),
{
    let (word,_,Ghost(ld))=a.load(Ordering::Acquire,Tracked(&mut *vs),Tracked(p));
    proof {
        if events[i].op.load_timestamp<ld.timestamp {
            retained(events,i,j,bit,ld.timestamp,word,ld.message_view);
            ThreadView::contains_trans(vs@,ld.message_view,events[i].start);
        }
    }
    (word,Ghost(ld.timestamp))
}

// A worker which consumed a causally subsequent park token can no
// longer read the mark history before that producer's notification.
fn after_token(a:&PAtomicWeakU64,bit:u64,Tracked(p):Tracked<&AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(events):Ghost<Seq<Rmw<u64>>>,
    Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,Ghost(tokens):Ghost<Seq<Rmw<u8>>>,
    Ghost(wake):Ghost<int>,Ghost(take):Ghost<int>)->(out:u64)
    requires a.loc()==p.loc(),chain(events,i,j),events[j].after==*p,
        events[i].after.loc()==p.loc(),events[i].order==set_order(),
        events[i].next==events[i].previous|bit,
        forall|k:int|i<k<=j ==> preserves(#[trigger] events[k],bit),
        events[i].before.hist().is_max_timestamp(events[i].op.load_timestamp),
        chain(tokens,wake,take),wake<take,tokens[wake].order==Ordering::AcqRel,
        tokens[take].order==Ordering::AcqRel,tokens[wake].start.contains(events[i].end),
        old(vs)@.contains(tokens[take].end),
    ensures (out & bit)==bit,final(vs)@.contains(events[i].start),
{
    proof {
        visible(tokens,wake,take);
        ThreadView::contains_trans(tokens[take].end,tokens[wake].start,events[i].end);
        ThreadView::contains_trans(vs@,tokens[take].end,events[i].end);
        reveal(linked);
        let mark=events[i];
        assert(mark.order==Ordering::Release);
        assert(valid(mark));
        p.get_timestamp_loc(mark.after,mark.end);
        p.get_timestamp_monotonic(vs@,mark.end);
        assert(p.get_timestamp(vs@).is_some());
        assert(p.get_timestamp(vs@).unwrap()>mark.op.load_timestamp);
    }
    let (word,_)=inspect_mark(a,Tracked(p),Tracked(vs),Ghost(events),Ghost(i),Ghost(j),bit);
    word
}

// Marks::next reads its initial word twice when it wraps. The two
// observations need not be equal. Earlier marks survive the split as
// long as their own bit has not been cleared between the snapshots.
proof fn split_scan(events:Seq<Rmw<u64>>,i:int,k:int,j:int,bit:u64,low:u64,
    first:u64,a:LoadData,start:ThreadView,through:ThreadView,
    second:u64,b:LoadData,resume:ThreadView,end:ThreadView)
    requires chain(events,i,j),i<=k<=j,events[i].order==set_order(),
        events[i].next==events[i].previous|bit,bit!=0,
        forall|n:int|i<n<=j ==> preserves(#[trigger] events[n],bit),
        events[i].before.hist().is_max_timestamp(events[i].op.load_timestamp),
        events[k].after.loc()==events[j].after.loc(),
        load_acquire(events[k].after,start,through,first,a.timestamp,a.message_view),
        load_acquire(events[j].after,resume,end,second,b.timestamp,b.message_view),
        events[i].op.load_timestamp<a.timestamp,resume.contains(through),
    ensures a.timestamp<=b.timestamp,(first & !low)!=0 || (second & low)!=0,
        end.contains(events[i].start),
{
    reveal(linked);
    events[j].after.get_timestamp_loc(events[k].after,through);
    events[j].after.get_timestamp_monotonic(resume,through);
    assert(a.timestamp<=b.timestamp);
    retained(events,i,k,bit,a.timestamp,first,a.message_view);
    retained(events,i,j,bit,b.timestamp,second,b.message_view);
    ThreadView::contains_trans(end,b.message_view,events[i].start);
    assert((first & !low)!=0u64 || (second & low)!=0u64) by(bit_vector)
        requires (first & bit)==bit,(second & bit)==bit,bit!=0u64;
}
}
}
