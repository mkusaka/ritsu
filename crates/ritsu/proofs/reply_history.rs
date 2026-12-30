use vstd::prelude::*;
fn main() {}
#[path = "../../verus-async/src/waiter.rs"]
mod waiter;
use waiter::{claim, register};
#[path = "../../verus-memory/src/transitions.rs"]
mod transitions;
use transitions::*;
#[path = "../src/channel/oneshot_steps.rs"]
mod steps;

verus! {
// A live receiver may still observe a sender's abandonment. A dead
// receiver may leave a live sender, but never an unread reply.
struct Reply<T,W> {
    slot:Slot<T>, waiting:Option<W>,
    sender:Ghost<bool>, receiver:Ghost<bool>, accepted:Ghost<Option<T>>,
    taken:Ghost<Option<T>>, discarded:Ghost<Option<T>>,
}
impl<T,W> Reply<T,W> {
    spec fn valid(self)->bool {
        &&& self.slot==Slot::<T>::Empty <==> self.sender@ && self.receiver@
        &&& self.waiting.is_some() ==> self.slot==Slot::<T>::Empty
        &&& self.sender@ ==> self.accepted@.is_none()
        &&& match self.accepted@ {
            None => !matches!(self.slot,Slot::Full(_)) && self.taken@.is_none() && self.discarded@.is_none(),
            Some(v) => if self.receiver@ {
                self.slot==Slot::Full(v) && self.taken@.is_none() && self.discarded@.is_none()
            } else {
                self.slot==Slot::<T>::Closed && ((self.taken@==Some(v) && self.discarded@.is_none())
                    || (self.discarded@==Some(v) && self.taken@.is_none()))
            },
        }
    }
    fn open()->(s:Self)
        ensures s.valid(),s.sender@,s.receiver@,s.waiting.is_none(),
    {
        Self{slot:Slot::Empty,waiting:None,sender:Ghost(true),receiver:Ghost(true),
            accepted:Ghost(None),taken:Ghost(None),discarded:Ghost(None)}
    }
    fn send(&mut self,v:T)->(out:(Result<(),T>,Option<W>))
        requires old(self).valid(),old(self).sender@,
        ensures final(self).valid(),!final(self).sender@,final(self).receiver@==old(self).receiver@,
            out.1==old(self).waiting,final(self).waiting.is_none(),
            if old(self).receiver@ {out.0==Ok::<(),T>(()) && final(self).accepted@==Some(v)}
            else {out.0==Err::<(),T>(v) && final(self).accepted@.is_none()},
    {
        let out=steps::complete(&mut self.slot,&mut self.waiting,v);
        self.sender=Ghost(false);
        self.accepted=Ghost(if self.receiver@ {Some(v)} else {None});
        out
    }
    fn poll(&mut self,w:W)->(out:(Result<T,TryTakeError>,Option<W>,Option<W>))
        requires old(self).valid(),old(self).receiver@,
        ensures final(self).valid(),final(self).sender@==old(self).sender@,
            final(self).accepted@==old(self).accepted@,out.1==old(self).waiting,
            final(self).receiver@==old(self).sender@,
            if old(self).sender@ {out.0==Err::<T,_>(TryTakeError::Empty) && final(self).waiting==Some(w)}
            else {final(self).taken@==old(self).accepted@ && match old(self).accepted@ {
                Some(v)=>out.0==Ok::<T,TryTakeError>(v),None=>out.0==Err::<T,_>(TryTakeError::Closed)}},
    {
        let out=steps::poll_once(&mut self.slot,&mut self.waiting,w);
        self.receiver=Ghost(self.sender@);
        self.taken=Ghost(self.accepted@);
        out
    }
    fn abandon(&mut self,sending:bool)->(out:(Slot<T>,Option<W>))
        requires old(self).valid(),if sending {old(self).sender@} else {old(self).receiver@},
        ensures final(self).valid(),final(self).sender@==(!sending && old(self).sender@),
            final(self).receiver@==(sending && old(self).receiver@),
            final(self).accepted@==old(self).accepted@,final(self).discarded@==old(self).accepted@,
            out==(old(self).slot,old(self).waiting),final(self).waiting.is_none(),
            final(self).slot==Slot::<T>::Closed,
    {
        let out=steps::retire(&mut self.slot,&mut self.waiting);
        proof {
            self.sender@ = !sending && self.sender@;
            self.receiver@ = sending && self.receiver@;
            self.discarded@ = self.accepted@;
        }
        out
    }
}
}
