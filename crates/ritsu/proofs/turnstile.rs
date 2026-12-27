// Compose the capacity-one semaphore with reader retirement. An active
// owner always occupies slot zero. A concurrent poll can enqueue or
// refresh but cannot obtain a second permit before the holder returns.
include!("drain.rs");
include!("shared/guard_restore.rs");

mod gate {
include!("holders.rs");
include!("shared/writer_gate.rs");
verus! {
#[derive(Clone,Copy,PartialEq,Eq)]
pub enum Turn {Read,Write}

pub struct Gate(Holders<Turn,u128>);

impl Gate {
    pub closed spec fn ok(self)->bool {
        self.0.valid() && self.0.cap==1 && forall|i:u128|
            #[trigger] self.0.owned@.contains_key(i) ==> i==0
    }

    pub closed spec fn owner(self)->Option<Turn> {
        if self.0.owned@.contains_key(0) {Some(self.0.owned@[0])} else {None}
    }

    pub fn new()->(g:Self)
        ensures g.ok(),g.owner().is_none(),
    {
        Self(Holders::new(1))
    }

    proof fn single(self)
        requires self.0.valid(),self.0.cap==1,
        ensures !(self.0.owned@.contains_key(0) && self.0.owned@.contains_key(1)),
    {
        let owners=self.0.owned@.dom();
        if owners.contains(0) && owners.contains(1) {
            vstd::set_lib::lemma_len_subset(self.0.pending@.dom(),self.0.futures@.dom());
            assert(owners.remove(0).contains(1));
            assert(owners.remove(0).len()>0);
        }
    }

    pub closed spec fn requested(self,r:Result<Turn,u128>)->Option<Turn> {
        match r {
            Ok(turn)=>Some(turn),
            Err(id)=>if self.0.futures@.contains_key(id) {Some(self.0.futures@[id])} else {None},
        }
    }

    pub fn poll(&mut self,r:Result<Turn,u128>,w:u128)
        requires old(self).ok(),
        ensures final(self).ok(),old(self).owner().is_some() ==> final(self).owner()==old(self).owner(),
            final(self).owner()!=old(self).owner() ==> final(self).owner()==old(self).requested(r),
    {
        if self.0.next==u128::MAX && self.0.free==0 && r.is_ok() {return;}
        if let Err(id)=r {
            if !self.0.futures.contains_key(&id) {return;}
        }
        let slot=if self.0.owned.contains_key(&0) {1u128}else{0u128};
        let _=self.0.poll(r,slot,w);
        proof {self.single();}
    }

    pub closed spec fn available(self)->bool {self.0.free>0}

    pub fn can_enter(&self)->(ok:bool)
        requires self.ok(),
        ensures ok==self.available(),ok ==> self.owner().is_none(),
    {
        if !free_turn(self.0.free) { return false; }
        assert(self.0.pending@.dom() =~= Set::<u128>::empty());
        assert(self.0.owned@.is_empty());
        true
    }

    pub fn try_turn(&mut self,turn:Turn)->(ok:bool)
        requires old(self).ok(),
        ensures final(self).ok(),
            ok==old(self).available(),
            final(self).calls()==old(self).calls(),final(self).queue()==old(self).queue(),
            final(self).fresh()==old(self).fresh(),
            if ok {old(self).owner().is_none() && final(self).owner()==Some(turn)}
            else {final(self).owner()==old(self).owner()},
    {
        let slot=if self.0.owned.contains_key(&0) {1u128}else{0u128};
        let mut request=Some(turn);
        let ok=self.0.try_acquire(slot,&mut request);
        proof {self.single();}
        ok
    }

    // Under the gate mutex a free turn is equivalent to taking and
    // returning the permit around reader admission. No queue change
    // and no callback are observable, so the runtime elides both moves.
    pub fn direct_read(&mut self)->(ok:bool)
        requires old(self).ok(),
        ensures final(self).ok(),final(self).owner()==old(self).owner(),
            ok ==> old(self).owner().is_none(),
    {
        if !free_turn(self.0.free) {return false;}
        assert(self.0.pending@.dom() =~= Set::<u128>::empty());
        assert(self.0.owned@.is_empty() && self.0.futures@.is_empty());
        let mut token=Some(Turn::Read);
        let took=self.0.try_acquire(0,&mut token);
        assert(took && self.0.owned@[0]==Turn::Read);
        let (_,wake)=self.0.release(0);
        assert(wake.is_none());
        assert(self.0.owned@ =~= old(self).0.owned@);
        assert(self.0.futures@==old(self).0.futures@ && self.0.pending@==old(self).0.pending@);
        assert(self.0.next==old(self).0.next && self.0.free==old(self).0.free);
        true
    }

    pub fn cancel(&mut self,id:u128)
        requires old(self).ok(),
        ensures final(self).ok(),final(self).owner()==old(self).owner(),
    {
        if self.0.futures.contains_key(&id) {
            let _=self.0.cancel(id);
        }
    }

    pub fn current(&self)->(out:Option<Turn>)
        requires self.ok(),
        ensures out==self.owner(),
    {
        match self.0.owned.get(&0) {Some(turn)=>Some(*turn),None=>None}
    }

    pub fn release(&mut self)
        requires old(self).ok(),old(self).owner().is_some(),
        ensures final(self).ok(),final(self).owner().is_none(),
    {
        let _=self.0.release(0);
    }

    pub fn retire(&mut self)
        requires old(self).ok(),
        ensures final(self).ok(),final(self).owner().is_none(),
    {
        self.0.retire();
    }
}
}
}

use gate::{Gate,Turn};
verus! {
enum Event<T> {
    Poll(Result<Turn,u128>,u128),
    Try(Turn),
    Cancel(u128),
    DirectRead,
    AdmitReader,
    ReleaseArc,
    Report,
    PollWriter(u128),
    MoveWriter,
    ReleaseTurn,
    Replace(T),
}

spec fn guarded<T>(slot:Option<PPtr<T>>,writer:Option<PPtr<T>>,pointer:PPtr<T>,
    observer:Option<u128>,turn:Option<Turn>,strong:usize,reports:usize)->bool {
    &&& 1<=strong<=reports
    &&& observer.is_some() ==> turn==Some(Turn::Write) && reports>1
    &&& if writer.is_some() {
        writer==Some(pointer) && slot.is_none() && turn==Some(Turn::Write) && reports==1
    } else {slot==Some(pointer)}
}

// Each command is one serialized operation. Reader drop is deliberately
// split so that several physical releases can precede their reports.
// Later gate acquisitions can queue or cancel at every intermediate cut.
fn run<T>(initial:T,mut events:Vec<Event<T>>)->(out:(Vec<T>,T))
    ensures if out.0@.len()==0 {out.1==initial} else {out.0@[0]==initial},
{
    let mut gate=Gate::new();
    let (pointer,Tracked(mut access))=PPtr::new(initial);
    let mut slot=Some(pointer);
    let mut writer=None;
    let mut observer=None;
    let mut reports=1usize;
    let mut strong=1usize;
    let (count,Tracked(mut physical))=PAtomicUsize::new(1);
    let mut retired=Vec::new();
    let ghost mut accepted=seq![initial];
    while events.len()>0
        invariant
            gate.ok(),guarded(slot,writer,pointer,observer,gate.owner(),strong,reports),
            physical.id()==count.id(),physical.value()==strong,
            access.pptr()==pointer,access.is_init(),
            accepted==retired@+seq![access.value()],
            accepted.len()>0,accepted[0]==initial,
        decreases events.len(),
    {
        match events.pop().unwrap() {
            Event::Poll(r,w)=>gate.poll(r,w),
            Event::Cancel(id)=>gate.cancel(id),
            Event::Try(turn)=>{
                if gate.try_turn(turn) {
                    assert(slot==Some(pointer) && observer.is_none());
                    if let Turn::Write=turn {
                        writer=reserve(&mut slot,reports);
                        if writer.is_none() {gate.release();}
                        else {assert(physical.value()==1);}
                    }
                }
            }
            Event::DirectRead=>{
                if reports<usize::MAX && gate.direct_read() {
                    assert(writer.is_none() && slot==Some(pointer) && observer.is_none());
                    let _=count.fetch_add(Tracked(&mut physical),1);
                    strong+=1;
                    add_reader(&mut reports);
                }
            }
            Event::AdmitReader=>{
                if let Some(Turn::Read)=gate.current() {
                    if reports<usize::MAX {
                        assert(writer.is_none() && slot==Some(pointer));
                        let _=count.fetch_add(Tracked(&mut physical),1);
                        strong+=1;
                        add_reader(&mut reports);
                    }
                    gate.release();
                }
            }
            Event::ReleaseArc=>{
                if strong>1 {
                    let _=count.fetch_sub(Tracked(&mut physical),1);
                    strong-=1;
                }
            }
            Event::Report=>{
                if strong<reports {
                    let _=finish_reader(&mut reports,&mut observer);
                }
            }
            Event::PollWriter(wake)=>{
                if let Some(Turn::Write)=gate.current() {
                    if writer.is_none() {
                        // Reader reports are separate commands. An initial
                        // probe that misses is a stutter if a report runs
                        // before the cloned observer can be registered.
                        let same=match observer {Some(id)=>id==wake,None=>false};
                        let mut turn=gate.current();
                        let (grant,_,_)=probe_writer(&mut slot,&mut turn,&mut observer,
                            reports,reports,same,|| wake);
                        if let Some((payload,permit))=grant {
                            assert(physical.value()==1 && turn.is_none());
                            assert(permit==Turn::Write && payload==pointer);
                            writer=Some(payload);
                        } else {
                            assert(turn==Some(Turn::Write) && slot==Some(pointer));
                        }
                    }
                }
            }
            Event::MoveWriter=>{
                if writer.is_some() {
                    // Move the exclusive authority to return the held turn.
                    // Its entire state, including the waiting queue, survives
                    // this transfer without an intervening release.
                    let ghost prior=gate;
                    let mut turn=Some(gate);
                    let (permit,owned)=guard_steps::transfer_writer(&mut turn,&mut writer);
                    assert(turn.is_none() && writer.is_none());
                    gate=permit.unwrap();
                    writer=owned;
                    assert(gate==prior && gate.owner()==Some(Turn::Write));
                    assert(writer==Some(pointer) && physical.value()==1);
                }
            }
            Event::ReleaseTurn=>{
                if gate.current().is_some() {
                    if writer.is_some() {
                        restore_guard(&mut slot,&mut writer);
                    } else {
                        let _=claim(&mut observer);
                    }
                    assert(slot==Some(pointer) && observer.is_none());
                    gate.release();
                }
            }
            Event::Replace(value)=>{
                if let Some(p)=writer {
                    assert(physical.value()==1 && gate.owner()==Some(Turn::Write));
                    let prior=p.replace(Tracked(&mut access),value);
                    retired.push(prior);
                    proof {
                        accepted=accepted.push(value);
                        assert(accepted =~= retired@+seq![access.value()]);
                    }
                }
            }
        }
    }
    if writer.is_some() {restore_guard(&mut slot,&mut writer);}
    let _=claim(&mut observer);
    gate.retire();
    while reports>1
        invariant 1<=strong<=reports,physical.id()==count.id(),
            physical.value()==strong,observer.is_none(),
        decreases strong as int + reports as int,
    {
        if strong>1 {
            let _=count.fetch_sub(Tracked(&mut physical),1);
            strong-=1;
        } else {
            let _=finish_reader(&mut reports,&mut observer);
        }
    }
    assert(physical.value()==1 && writer.is_none() && gate.owner().is_none());
    let last=count.fetch_sub(Tracked(&mut physical),1);
    assert(last==1 && physical.value()==0);
    let value=slot.unwrap().into_inner(Tracked(access));
    assert(accepted==retired@+seq![value]);
    (retired,value)
}
}

verus! {
// Retirement fails before the refreshing writer receives the payload.
// The final reader can depart during clone (the incoming observer is
// unused) or during retirement (the outgoing observer releases it).
// Return the retired observer first and the wake recipient second.
// Callback unwind is an input. Drop must release the still-held gate
// and leave the payload in the slot for the selected successor.
fn final_reader_during_refresh<T,W>(gate:&mut Gate,value:T,previous:W,next:W,wake:u128,repoll:u128,
    during_clone:bool,unwinding:bool)
    ->(out:(W,W,u128,u128,T))
    requires old(gate).ok(),old(gate).owner()==Some(Turn::Write),
        old(gate).fresh()<u128::MAX,old(gate).queue().is_empty(),old(gate).calls().is_empty(),
    ensures final(gate).ok(),final(gate).owner().is_none(),
        final(gate).queue().is_empty(),final(gate).calls().is_empty(),
        out==if during_clone {(next,previous,wake,repoll,value)}
             else {(previous,next,wake,repoll,value)},
{
    let (ptr,Tracked(access))=PPtr::new(value);
    let mut slot=Some(ptr);
    let (count,Tracked(mut physical))=PAtomicUsize::new(2);
    let mut refs=2usize;
    let mut observer=Some(previous);
    let id=gate.enqueue_turn(Turn::Write,wake);
    let probe=reserve(&mut slot,refs);
    assert(probe.is_none());
    let (retired,selected)=if during_clone {
        let _=count.fetch_sub(Tracked(&mut physical),1);
        let notice=finish_reader(&mut refs,&mut observer);
        let (ready,unused)=wait_writer(refs,&mut observer,next);
        assert(ready && unused==Some(next) && notice==Some(previous));
        (unused,notice)
    } else {
        let (ready,old)=wait_writer(refs,&mut observer,next);
        assert(!ready && old==Some(previous));
        let _=count.fetch_sub(Tracked(&mut physical),1);
        let notice=finish_reader(&mut refs,&mut observer);
        assert(notice==Some(next));
        (old,notice)
    };
    assert(physical.value()==1 && refs==1 && slot==Some(ptr));
    let stale=claim(&mut observer);
    assert(stale.is_none());

    let ghost before=gate.queue();
    assert(before.contains_pair(id,wake));
    let handoff=gate.release_notice().unwrap();
    assert(before.contains_key(handoff.0));
    assert(handoff==(id,wake));
    assert(gate.queue() =~= Map::empty());
    assert(gate.calls().contains_pair(id,Turn::Write));
    let unused=gate.selected_turn(Turn::Write,id,repoll);
    assert(gate.calls() =~= Map::empty());

    let mut writer=reserve(&mut slot,refs);
    assert(writer==Some(ptr));
    let mut credit=Some(gate.current().unwrap());
    let turn=transfer_and_return(&mut slot,&mut credit,&mut writer);
    assert(turn==Turn::Write && slot==Some(ptr));
    let notice=gate.release_notice();
    assert(notice.is_none());
    assert(gate.owner().is_none());
    let (stored,guarded)=dispose_last_owner(slot,unwinding);
    assert(guarded==unwinding);
    let last=count.fetch_sub(Tracked(&mut physical),1);
    assert(last==1 && physical.value()==0);
    let payload=stored.into_inner(Tracked(access));
    (retired.unwrap(),selected.unwrap(),handoff.1,unused,payload)
}
}

verus! {
// Two lock references remain. The callback cancels the only other
// owner and then fails. The guard must retain its reference until it
// has returned the turn, including a reentrant writer cancellation.
fn final_guard_notification<T>(gate:&mut Gate,value:T,wake:u128,writer:bool)
    ->(out:(u128,T))
    requires old(gate).ok(),old(gate).owner()==Some(Turn::Write),
        old(gate).fresh()<u128::MAX,old(gate).queue().is_empty(),old(gate).calls().is_empty(),
    ensures final(gate).ok(),final(gate).owner().is_none(),
        final(gate).queue().is_empty(),final(gate).calls().is_empty(),out==(wake,value),
{
    let (ptr,Tracked(payload))=PPtr::new(value);
    let (owners,Tracked(mut refs))=PAtomicUsize::new(2);
    let mut slot=Some(ptr);
    let notification=if writer {
        let mut held=reserve(&mut slot,1);
        let id=gate.enqueue_turn(Turn::Read,wake);
        let mut permit=gate.current();
        let turn=transfer_and_return(&mut slot,&mut permit,&mut held);
        assert(turn==Turn::Write && slot==Some(ptr));
        let ghost queued=gate.queue();
        assert(queued.contains_pair(id,wake));
        let selected=gate.release_notice().unwrap();
        assert(queued.contains_key(selected.0));
        assert(selected==(id,wake));
        assert(gate.queue() =~= Map::empty());
        let (retired,forward)=gate.cancel_notice(id);
        assert(retired.is_none() && forward.is_none());
        assert(gate.calls() =~= Map::empty());
        selected.1
    } else {
        // A draining writer already holds the turn while the final
        // reader leaves. Its cancellation releases the gate itself.
        let mut count=2usize;
        let mut observer=Some(wake);
        let selected=finish_reader(&mut count,&mut observer).unwrap();
        assert(count==1 && observer.is_none());
        let stale=claim(&mut observer);
        let forwarded=gate.release_notice();
        assert(stale.is_none() && forwarded.is_none());
        selected
    };
    assert(slot==Some(ptr) && gate.owner().is_none());
    let (lock,Tracked(storage))=PPtr::new(slot);
    let mut owner=Some(lock);
    let other=owners.fetch_sub(Tracked(&mut refs),1);
    assert(other==2 && refs.value()==1);
    // The outstanding callback unwinds into the final field destructor.
    let isolated=guard_steps::take_on_panic(&mut owner,true).unwrap();
    assert(owner.is_none() && isolated==lock);
    let last=owners.fetch_sub(Tracked(&mut refs),1);
    assert(last==1 && refs.value()==0);
    let restored=isolated.into_inner(Tracked(storage)).unwrap();
    (notification,restored.into_inner(Tracked(payload)))
}
}
