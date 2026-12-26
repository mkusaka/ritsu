include!("locks.rs");
include!("../../verus-async/src/waiter.rs");
include!("../src/sync/drain_steps.rs");
use vstd::atomic::PAtomicUsize;
use vstd::simple_pptr::PPtr;

macro_rules! observer_client {
    (pub fn register<W>($q:ident:&mut Option<W>, $v:ident:W)->Option<W> $replace:block
     pub fn claim<W>($s:ident:&mut Option<W>)->Option<W> $claim:block) => {
        verus! {
            fn register<W>($q:&mut Option<W>,$v:W)->(out:Option<W>)
                ensures out==*old($q), *final($q)==Some($v),
            $replace
            fn claim<W>($s:&mut Option<W>)->(out:Option<W>)
                ensures out==*old($s), final($s).is_none(),
            $claim
        }
    }
}
waiter_transitions!(observer_client);

macro_rules! checked_drain {
    (fn add_reader($r:ident:&mut usize) $add:block
     fn finish_reader<W>($n:ident:&mut usize, $w:ident:&mut Option<W>)->Option<W> $finish:block
     fn wait_writer<W>($c:ident:usize,$a:ident:&mut Option<W>,$x:ident:W)->(bool,Option<W>) $wait:block
     fn reserve<T>($s:ident:&mut Option<T>, $m:ident:usize)->Option<T> $reserve:block) => {
        verus! {
            fn add_reader($r:&mut usize)
                requires *old($r)<usize::MAX,
                ensures *final($r)==*old($r)+1,
            $add
            fn finish_reader<W>($n:&mut usize,$w:&mut Option<W>)->(out:Option<W>)
                requires *old($n)>1,
                ensures *final($n)+1==*old($n),
                    if *final($n)==1 {out==*old($w) && final($w).is_none()}
                    else {out.is_none() && *final($w)==*old($w)},
            $finish
            fn wait_writer<W>($c:usize,$a:&mut Option<W>,$x:W)->(out:(bool,Option<W>))
                requires $c>=1, $c==1 ==> old($a).is_none(),
                ensures out.0==($c==1),
                    if out.0 {out.1==Some($x) && final($a).is_none()}
                    else {out.1==*old($a) && *final($a)==Some($x)},
            $wait
            fn reserve<T>($s:&mut Option<T>,$m:usize)->(out:Option<T>)
                requires $m>=1,
                ensures if $m==1 {out==*old($s) && final($s).is_none()}
                    else {out.is_none() && *final($s)==*old($s)},
            $reserve
        }
    }
}
drain_steps!(checked_drain);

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
