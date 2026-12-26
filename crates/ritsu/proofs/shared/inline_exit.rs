// The caller supplies the poll and in-place cleanup outcomes. Keep
// payload permission, unlock, credit return, join and discard separate.
include!("../../src/runtime/reply/exit_steps.rs");

verus! {
struct Exit<F,T,B,W> {
    body:vstd::simple_pptr::PPtr<Option<F>>,
    perm:Tracked<vstd::simple_pptr::PointsTo<Option<F>>>,
    locked:bool,
    returned:Option<usize>,
    worker:Option<Option<B>>,
    slot:Slot<Result<T,()>,W>,
    sent:Option<(Option<B>,Result<Option<W>,Result<T,()>>)>,
    rejected:Option<Result<T,()>>,
}

impl<F,T,B,W> Exit<F,T,B,W> {
    spec fn owns(&self)->bool {
        self.perm@.pptr()==self.body && self.perm@.is_init()
    }
    fn destroy(&mut self,clean:bool)->(out:bool)
        requires old(self).owns(),old(self).locked,old(self).perm@.value().is_some(),
        ensures final(self).owns(),final(self).perm@.value().is_none(),out==clean,
            *final(self)==(Exit{perm:final(self).perm,..*old(self)}),
    {
        if !cfg!(keep_payload_control) {*self.body.borrow_mut(Tracked(self.perm.borrow_mut()))=None;}
        clean
    }
    fn unlock(&mut self,retained:bool)
        requires old(self).owns(),old(self).locked,old(self).perm@.value().is_some()==retained,
        ensures *final(self)==(Exit{locked:false,..*old(self)}),
    {
        self.locked=false;
    }
    fn release(&mut self,position:usize)
        requires !old(self).locked,old(self).returned.is_none(),
        ensures *final(self)==(Exit{returned:Some(position),..*old(self)}),
    {
        self.returned=Some(position);
    }
    fn publish(&mut self,value:Result<T,()>)
        requires old(self).returned.is_some(),old(self).sent.is_none(),
        ensures *final(self)==(Exit{worker:None,slot:final(self).slot,sent:final(self).sent,..*old(self)}),
            final(self).sent.is_some(),
            final(self).sent.unwrap().0==match old(self).worker {Some(w)=>w,None=>None},
            finished(old(self).slot,value,final(self).slot,final(self).sent.unwrap().1),
    {
        self.sent=Some(resolve_pair(&mut self.worker,&mut self.slot,value));
    }
    fn dispose(&mut self,unused:Option<Result<T,()>>)
        requires old(self).sent.is_some(),old(self).rejected.is_none(),
        ensures *final(self)==(Exit{rejected:unused,..*old(self)}),
    {
        self.rejected=unused;
    }
}

spec fn answer<T>(poll:Option<Result<Poll<T>,()>>)->Result<T,()> {
    match poll {Some(Ok(Poll::Ready(v)))=>Ok(v),_=>Err(())}
}
fn project_exit<F,T,B,W>(state:&mut Exit<F,T,B,W>,credit:&mut Option<usize>,
        poll:Option<Result<Poll<T>,()>>,clean:bool)->(out:Poll<()>)
    requires old(state).owns(),old(state).locked,old(state).perm@.value().is_some(),
        old(state).returned.is_none(),old(state).sent.is_none(),old(state).rejected.is_none(),
        old(credit).is_some(),
    ensures final(state).owns(),final(state).body==old(state).body,
        if poll==Some(Ok(Poll::<T>::Pending)) {
            &&& out==Poll::<()>::Pending
            &&& *final(credit)==*old(credit) && *final(state)==(Exit{locked:false,..*old(state)})
        } else {
            &&& out==Poll::Ready(()) && final(credit).is_none()
            &&& final(state).perm@.value().is_none() && !final(state).locked
            &&& final(state).returned==*old(credit)
            &&& final(state).worker.is_none() && final(state).sent.is_some()
            &&& final(state).sent.unwrap().0==match old(state).worker {Some(w)=>w,None=>None}
            &&& finished(old(state).slot,if clean {answer(poll)} else {Err(())},
                    final(state).slot,final(state).sent.unwrap().1)
            &&& final(state).rejected==if clean {None} else {Some(answer(poll))}
        },
{
    exit_steps!(credit,poll,(),
        destroy:state.destroy(clean),unlock:if !cfg!(hold_guard_control) {state.unlock(credit.is_some())},
        release:|c| state.release(c),
        resolve:|r| state.publish(r),
        discard:|v| state.dispose(v),
    )
}
}
