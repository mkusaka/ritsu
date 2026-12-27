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
