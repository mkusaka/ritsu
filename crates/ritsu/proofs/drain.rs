include!("locks.rs");
#[path = "../../verus-async/src/waiter.rs"]
mod waiter;
use waiter::{claim,register};
#[path = "../src/sync/drain_steps.rs"]
mod drain_steps;
use drain_steps::{add_reader, finish_reader, reserve, wait_writer};
use vstd::atomic::PAtomicUsize;
use vstd::simple_pptr::PPtr;

verus! {
// The base reference remains live. Readers can retire the physical
// reference before acquiring the lock to report their departure. A
// delayed report overcounts and therefore cannot admit a writer early.
fn reader_lifetime<T>(value:T, readers:usize, order:Vec<bool>)->(out:T)
    requires readers<usize::MAX,
    ensures out==value,
{
    let (pointer,Tracked(perm))=PPtr::new(value);
    let mut slot=Some(pointer);
    let (count,Tracked(mut physical))=PAtomicUsize::new(1);
    let mut refs=1usize;
    while refs<=readers
        invariant refs>=1, refs<=readers+1, readers<usize::MAX,
            physical.id()==count.id(), physical.value()==refs,
        decreases readers+1-refs,
    {
        let _=count.fetch_add(Tracked(&mut physical),1);
        add_reader(&mut refs);
    }

    let mut observer=None;
    let (ready,old)=wait_writer(refs,&mut observer,1u8);
    assert(ready==(readers==0));
    let mut i=0usize;
    let mut strong=refs;
    while refs>1
        invariant 1<=strong<=refs, physical.id()==count.id(), physical.value()==strong,
            observer.is_some()==(refs>1), observer.is_some() ==> observer==Some(1u8),
            slot==Some(pointer), i<=order.len(),
        decreases refs as int + strong as int,
    {
        let early=if i<order.len() {
            let bit=order[i];
            i+=1;
            bit
        } else {false};
        let attempt=reserve(&mut slot,refs);
        assert(attempt.is_none());
        if strong==refs || (early && strong>1) {
            let _=count.fetch_sub(Tracked(&mut physical),1);
            strong-=1;
        } else {
            let wake=finish_reader(&mut refs,&mut observer);
            assert(wake.is_some()==(refs==1));
            if wake.is_some() {assert(wake==Some(1u8));}
        }
    }
    assert(physical.value()==1 && observer.is_none());
    let sole=reserve(&mut slot,refs).unwrap();
    assert(slot.is_none());
    restore(&mut slot,sole);
    slot.unwrap().into_inner(Tracked(perm))
}

// A cancelled writer relinquishes its observer before releasing the
// gate. A successor can register safely even when earlier readers remain.
fn cancellation<W>(refs:usize, first:W, second:W)->(out:(W,W))
    requires refs>1,
    ensures out==(first,second),
{
    let mut waiting=None;
    let (ready,_)=wait_writer(refs,&mut waiting,first);
    assert(!ready);
    let cancelled=claim(&mut waiting).unwrap();
    let (_,old)=wait_writer(refs,&mut waiting,second);
    assert(old.is_none());
    (cancelled,claim(&mut waiting).unwrap())
}
}

verus! {
// Serialize the final reader report before cancellation, between owners,
// or after the successor registers. A detached old callback may remain in
// flight throughout. Each observer leaves once, even if the two values are
// equal, and only a ready poll can remove the successor's gate credit.
fn cancelled_writer_race<W,P>(first:W,second:W,retry:W,credit:P,cut:u8)
    ->(out:(W,W,W,P))
    ensures out==(first,second,retry,credit),
{
    let mut refs=2usize;
    let mut slot=None;
    let (early,old)=wait_writer(refs,&mut slot,first);
    assert(!early && old.is_none());
    let before=if cut==0 {finish_reader(&mut refs,&mut slot)} else {None};
    let cancelled=claim(&mut slot);
    let retired=match before {
        Some(w)=>{assert(cancelled.is_none());w},
        None=>cancelled.unwrap(),
    };
    assert(retired==first && slot.is_none());
    if cut==1 {
        let missed=finish_reader(&mut refs,&mut slot);
        assert(missed.is_none());
    }
    let mut permit=Some(credit);
    let (ready,unused)=wait_writer(refs,&mut slot,second);
    let delivered=if ready {
        unused.unwrap()
    } else {
        assert(refs==2 && unused.is_none());
        let wake=finish_reader(&mut refs,&mut slot).unwrap();
        let (complete,extra)=wait_writer(refs,&mut slot,retry);
        assert(complete && extra==Some(retry));
        let owned=withdraw(&mut permit).unwrap();
        assert(permit.is_none() && slot.is_none());
        return (retired,wake,extra.unwrap(),owned);
    };
    let owned=withdraw(&mut permit).unwrap();
    assert(permit.is_none() && slot.is_none());
    (retired,delivered,retry,owned)
}
}

verus! {
// A positive waker comparison means the registration still reaches
// this task. Otherwise reports can run across the unlocked clone.
fn probe_writer<T,P,W,F:FnOnce()->W>(slot:&mut Option<T>,permit:&mut Option<P>,
    waiting:&mut Option<W>,initial:usize,remaining:usize,same:bool,build:F)
    ->(out:(Option<(T,P)>,Option<W>,Option<W>))
    requires old(slot).is_some(),old(permit).is_some(),1<=remaining<=initial,
        initial==1 ==> old(waiting).is_none(),
        same ==> old(waiting).is_some() && remaining==initial,
        initial>1 && !same ==> build.requires(()),
    ensures if remaining==1 {
            out.0==Some((old(slot).unwrap(),old(permit).unwrap()))
                && final(slot).is_none() && final(permit).is_none() && final(waiting).is_none()
        } else {
            out.0.is_none() && *final(slot)==*old(slot) && *final(permit)==*old(permit)
        },
        if initial==1 || same {
            out.1.is_none() && out.2.is_none() && *final(waiting)==*old(waiting)
        } else if remaining==1 {
            out.1.is_some() && build.ensures((),out.1.unwrap()) && out.2==*old(waiting)
        } else {
            out.1==*old(waiting) && out.2.is_none()
                && final(waiting).is_some() && build.ensures((),final(waiting).unwrap())
        },
{
    if let Some(value)=reserve(slot,initial) {
        return (Some((value,withdraw(permit).unwrap())),None,None);
    }
    if same {return (None,None,None);}
    let next=build();
    let mut refs=initial;
    let mut notice=None;
    while refs>remaining
        invariant remaining>=1,refs>=remaining,
            if refs>1 {notice.is_none() && *waiting==*old(waiting)}
            else {notice==*old(waiting) && waiting.is_none()},
        decreases refs,
    {
        notice=finish_reader(&mut refs,waiting);
    }
    let (ready,retired)=wait_writer(refs,waiting,next);
    if !ready {return (None,retired,notice);}
    let value=reserve(slot,refs).unwrap();
    (Some((value,withdraw(permit).unwrap())),retired,notice)
}
}
