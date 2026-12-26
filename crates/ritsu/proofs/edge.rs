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

// Feasible cut: after a successful direct enrollment, the edge mutex
// serializes slot edits and generations do not wrap. Overflow listeners
// use the separate event history. A final edge for a completed wait is
// supplied by the environment. Callback execution is outside this cut.
verus! {
#[derive(Copy,Clone)]
pub enum EdgeEdit {
    Enroll,
    Poll(u64),
    Cancel(u64),
    Notify,
}

// Track one listener across arbitrary refreshes and peer operations.
// A captured Some(None) means selection before the very first poll.
pub fn settle(start:u64,after_poll:bool,subscribed:usize,rechecked:usize,
    edits:&Vec<EdgeEdit>,retiring:bool)->(out:State)
    requires start<u64::MAX,subscribed<rechecked,
    ensures out.valid(),out.counter()>start,out.retired((start+1) as u64),
{
    let mut high=start;
    let mut slot=None::<(u64,Option<usize>)>;
    let key=enroll(&mut high,&mut slot).unwrap();
    let mut latest=None;
    if after_poll {
        let installed=refresh_edge(&mut slot,key,subscribed);
        assert(installed.0 && installed.1.is_none());
        latest=Some(subscribed);
    }
    let mut captured=None;
    let mut i=0;
    while i<edits.len()
        invariant i<=edits.len(),key==start+1,key<=high,
            slot.is_some() ==> slot.unwrap().0==high,
            if captured.is_none() {
                high==key && slot==Some((key,latest))
            } else {
                captured==Some(latest) && (slot.is_some() ==> high>key)
            },
        decreases edits.len()-i,
    {
        match edits[i] {
            EdgeEdit::Enroll=>{
                let _=enroll(&mut high,&mut slot);
            }
            EdgeEdit::Poll(id)=>{
                let (pending,retired)=refresh_edge(&mut slot,id,i);
                if id==key {
                    if captured.is_none() {
                        assert(pending && retired==latest);
                        latest=Some(i);
                    } else {
                        assert(!pending && retired==Some(i));
                    }
                }
            }
            EdgeEdit::Cancel(id)=>{
                if id!=key {
                    let _=detach_edge(&mut slot,id);
                }
            }
            EdgeEdit::Notify=>{
                let held=detach_edge(&mut slot,high);
                if captured.is_none() {
                    captured=Some(held);
                    if cfg!(lose_edge_capture) {captured=None;}
                }
            }
        }
        i+=1;
    }
    let mut withdrawn=None;
    if retiring {
        let observer=detach_edge(&mut slot,key);
        if captured.is_none() {
            assert(observer==latest);
            withdrawn=Some(observer);
        } else {
            assert(observer.is_none());
        }
    } else if captured.is_none() {
        captured=Some(detach_edge(&mut slot,high));
    }
    assert(captured.is_some()!=withdrawn.is_some());
    assert(if captured.is_some() {captured==Some(latest)} else {retiring && withdrawn==Some(latest)});
    assert(slot.is_some() ==> slot.unwrap().0>key);
    // Capture the actual state before testing an adversarial reuse.
    // The synthetic successor below must not enter the carried history.
    let actual=State{high,slot};
    assert(actual.valid() && actual.retired(key));
    // Even after reuse or permanent exhaustion, a stale poll or drop
    // cannot replace the owner or recover its stored callback.
    let _=enroll(&mut high,&mut slot);
    let ghost successor=slot;
    let (pending,unused)=refresh_edge(&mut slot,key,rechecked);
    assert(!pending && unused==Some(rechecked));
    let target=if cfg!(cancel_edge_successor) {high} else {key};
    let removed=detach_edge(&mut slot,target);
    assert(slot==successor);
    assert(removed.is_none());
    actual
}
}

verus! {
pub fn direct(start:u64,occupied:bool)->(out:bool)
    ensures out==(!occupied && start<u64::MAX),
{
    let mut high=start;
    let mut slot=if occupied {Some((start,None::<usize>))} else {None};
    enroll(&mut high,&mut slot).is_some()
}
}

verus! {
// At each subscription boundary the slot either belongs to a peer or
// is vacant. A successful direct enrollment must advance the generation.
// Between subscriptions, peer traffic may occupy or clear the slot.
pub struct State {
    high:u64,
    slot:Option<(u64,Option<usize>)>,
}

impl State {
    pub closed spec fn valid(&self)->bool {
        self.slot.is_some() ==> self.slot.unwrap().0==self.high
    }

    pub closed spec fn counter(&self)->u64 {self.high}
    pub closed spec fn vacant(&self)->bool {self.slot.is_none()}

    // A released identity may equal the high watermark while vacant.
    // Re-enrollment advances the watermark before occupying the slot.
    pub closed spec fn retired(&self,id:u64)->bool {
        id<self.high || (id==self.high && self.slot.is_none())
    }
}

pub fn initial()->(out:State)
    ensures out.valid(),out.vacant(),out.counter()==0,
{
    State{high:0,slot:None}
}

pub fn available(state:&State)->(out:Option<u64>)
    requires state.valid(),
    ensures out.is_some()==(state.vacant() && state.counter()<u64::MAX),
        out.is_some() ==> out.unwrap()==state.counter() && out.unwrap()<u64::MAX,
{
    if direct(state.high,state.slot.is_some()) {Some(state.high)} else {None}
}

pub fn apply(state:State,edits:&Vec<EdgeEdit>)->(out:State)
    requires state.valid(),
    ensures out.valid(),out.counter()>=state.counter(),
        state.counter()==u64::MAX ==> out.counter()==u64::MAX,
        edits@.len()==0 ==> out==state,
        state.vacant() && out.counter()==state.counter() ==> out.vacant(),
        forall|id:u64| #[trigger] state.retired(id) ==> out.retired(id),
{
    let mut high=state.high;
    let mut slot=state.slot;
    let mut i=0;
    while i<edits.len()
        invariant i<=edits.len(),state.high<=high,
            slot.is_some() ==> slot.unwrap().0==high,
            i==0 ==> high==state.high && slot==state.slot,
            state.slot.is_none() && high==state.high ==> slot.is_none(),
        decreases edits.len()-i,
    {
        match edits[i] {
            EdgeEdit::Enroll=>{let _=enroll(&mut high,&mut slot);}
            EdgeEdit::Poll(id)=>{let _=refresh_edge(&mut slot,id,i);}
            EdgeEdit::Cancel(id)=>{let _=detach_edge(&mut slot,id);}
            EdgeEdit::Notify=>{let _=detach_edge(&mut slot,high);}
        }
        i+=1;
    }
    let out=State{high,slot};
    assert forall|id:u64| #[trigger] state.retired(id) implies out.retired(id) by {}
    out
}

// Check the actual refresh and drop of an old handle across any number
// of later peer publications, including exhaustion of the counter.
fn stale_after_history(state:State,edits:&Vec<EdgeEdit>,id:u64,label:usize)
    requires state.valid(),state.retired(id),
{
    let later=apply(state,edits);
    assert(later.retired(id));
    let mut slot=later.slot;
    let (pending,unused)=refresh_edge(&mut slot,id,label);
    assert(!pending && unused==Some(label));
    let retired=detach_edge(&mut slot,id);
    assert(retired.is_none());
    assert(slot==later.slot);
}
}
