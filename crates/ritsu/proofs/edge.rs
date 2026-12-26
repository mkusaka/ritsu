use vstd::prelude::*;
include!("../src/io/edge_steps.rs");
macro_rules! checked {
    (fn enroll<W>($h:ident:&mut u64,$s:ident:&mut Option<(u64,Option<W>)>)->Option<u64> $a:block
     fn exchange<W>($q:ident:&mut Option<(u64,Option<W>)>,$i:ident:u64,$w:ident:W)->Result<Option<W>,W> $b:block
     fn detach_edge<W>($r:ident:&mut Option<(u64,Option<W>)>,$j:ident:u64)->Option<W> $c:block) => {
        verus! {
            fn enroll<W>($h:&mut u64,$s:&mut Option<(u64,Option<W>)>)->(out:Option<u64>)
                ensures out.is_some() <==> old($s).is_none() && *old($h)<u64::MAX,
                    out.is_some() ==> *final($h)==*old($h)+1 && out==Some(*final($h))
                        && *final($s)==Some((*final($h),None::<W>)),
                    out.is_none() ==> *final($s)==*old($s) && *final($h)==*old($h),
            $a
            fn exchange<W>($q:&mut Option<(u64,Option<W>)>,$i:u64,$w:W)->(out:Result<Option<W>,W>)
                ensures if old($q).is_some() && old($q).unwrap().0==$i {
                    out==Ok::<Option<W>,W>(old($q).unwrap().1) && *final($q)==Some(($i,Some($w)))
                } else {out==Err::<Option<W>,W>($w) && *final($q)==*old($q)},
            $b
            fn detach_edge<W>($r:&mut Option<(u64,Option<W>)>,$j:u64)->(out:Option<W>)
                ensures if old($r).is_some() && old($r).unwrap().0==$j {
                    out==old($r).unwrap().1 && final($r).is_none()
                } else {out.is_none() && *final($r)==*old($r)},
            $c
        }
    };
}
edge_steps!(checked);
verus! {
// A detached listener can be polled or destroyed after reuse. Neither
// action may consume the successor's registration.
fn stale<W>(mut high:u64,a:W,b:W,c:W)->(out:(W,W,W))
    requires high<u64::MAX-1,
    ensures out==(a,b,c),
{
    let mut slot=None;
    let first=enroll(&mut high,&mut slot).unwrap();
    let _=exchange(&mut slot,first,a);
    let overflow=enroll(&mut high,&mut slot);
    assert(overflow.is_none());
    let wake=detach_edge(&mut slot,high).unwrap();
    let next=enroll(&mut high,&mut slot).unwrap();
    let _=exchange(&mut slot,next,b);
    let unused=exchange(&mut slot,first,c).err().unwrap();
    let cancelled=detach_edge(&mut slot,first);
    assert(cancelled.is_none());
    (wake,detach_edge(&mut slot,high).unwrap(),unused)
}
}
fn main(){}

use vstd::simple_pptr::PPtr;
verus! {
fn callback_ownership<W>(a:W,b:W,c:W,early:bool,cancel:bool)->(out:(W,W,W))
    ensures out==(a,b,c),
{
    let (first,Tracked(pa))=PPtr::new(a);
    let (second,Tracked(pb))=PPtr::new(b);
    let (third,Tracked(pc))=PPtr::new(c);
    let mut slot=None;
    let mut high=0u64;
    let id=enroll(&mut high,&mut slot).unwrap();
    if early {
        let pre=detach_edge(&mut slot,id);
        assert(pre.is_none());
    }
    let installed=exchange(&mut slot,id,first);
    let updated=exchange(&mut slot,id,second);
    let held=if cancel {detach_edge(&mut slot,id)} else {detach_edge(&mut slot,high)};
    let duplicate=detach_edge(&mut slot,high);
    assert(duplicate.is_none());
    let unused=exchange(&mut slot,id,third).err().unwrap();
    let x=if early {installed.err().unwrap()} else {updated.ok().unwrap().unwrap()};
    let y=if early {updated.err().unwrap()} else {held.unwrap()};
    (x.into_inner(Tracked(pa)),y.into_inner(Tracked(pb)),unused.into_inner(Tracked(pc)))
}
}

macro_rules! checked_refresh {
    (fn refresh_edge<W>($q:ident:&mut Option<(u64,Option<W>)>,$i:ident:u64,$w:ident:W)->(bool,Option<W>) $body:block) => {
        verus! {
            fn refresh_edge<W>($q:&mut Option<(u64,Option<W>)>,$i:u64,$w:W)->(out:(bool,Option<W>))
                ensures out.0==(old($q).is_some() && old($q).unwrap().0==$i),
                    if out.0 {out.1==old($q).unwrap().1 && *final($q)==Some(($i,Some($w)))}
                    else {out.1==Some($w) && *final($q)==*old($q)},
            $body
        }
    }
}
refresh_steps!(checked_refresh);

verus! {
// Retiring an old observer can immediately detach and reuse the slot.
// A later poll by the first waiter cannot overwrite the new observer.
fn reentrant_refresh<W>(a:W,b:W,c:W,d:W)->(out:(W,W,W,W))
    ensures out==(a,b,c,d),
{
    let (first,Tracked(pa))=PPtr::new(a);
    let (replacement,Tracked(pb))=PPtr::new(b);
    let (successor,Tracked(pc))=PPtr::new(c);
    let (stale,Tracked(pd))=PPtr::new(d);
    let mut slot=None;
    let mut high=0u64;
    let id=enroll(&mut high,&mut slot).unwrap();
    let initial=refresh_edge(&mut slot,id,first);
    assert(initial.0 && initial.1.is_none());
    let (pending,retired)=refresh_edge(&mut slot,id,replacement);
    assert(pending);
    let old=retired.unwrap().into_inner(Tracked(pa));
    let selected=detach_edge(&mut slot,high).unwrap();
    let new_id=enroll(&mut high,&mut slot).unwrap();
    let installed=refresh_edge(&mut slot,new_id,successor);
    assert(installed.0 && installed.1.is_none());
    let (waiting,unused)=refresh_edge(&mut slot,id,stale);
    assert(!waiting);
    let cancelled=detach_edge(&mut slot,id);
    assert(cancelled.is_none());
    let current=detach_edge(&mut slot,high).unwrap();
    (old,selected.into_inner(Tracked(pb)),current.into_inner(Tracked(pc)),unused.unwrap().into_inner(Tracked(pd)))
}
}
