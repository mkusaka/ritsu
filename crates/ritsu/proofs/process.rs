// scripts/process-proof.py injects the current Handle method bodies.
#![allow(dead_code)]
use vstd::prelude::*;
fn main() {}
verus! {
type Wait = Result<Option<u8>,()>;
struct Process {
    incarnation:u64,
    active:bool,
    checked:bool,
    next:Wait,
    later:Wait,
    sent:Ghost<nat>,
    result:Result<(),()>,
}
impl Process {
    fn try_wait(&mut self)->(out:Wait)
        requires old(self).active,
        ensures out==old(self).next,
            *final(self)==(Process{next:old(self).later,active:out==Ok(None),
                checked:out==Ok(None),..*old(self)}),
    {
        let out=self.next;
        self.next=self.later;
        self.active=matches!(out,Ok(None));
        self.checked=self.active;
        out
    }
    fn kill(&mut self)->(out:Result<(),()>)
        requires old(self).active,old(self).checked,
        ensures out==old(self).result,
            *final(self)==(Process{checked:false,sent:Ghost(old(self).sent@+1),..*old(self)}),
    {
        self.checked=false;
        self.sent=Ghost(self.sent@+1);
        self.result
    }
}
// TYPES
impl Handle {
    spec fn child(self)->Process {self.process.unwrap()}
    spec fn valid(self)->bool {
        self.process.is_some() && self.child().active==(self.state==State::Running)
    }
    spec fn status(self)->Wait {
        match self.state {
            State::Running=>self.child().next,
            State::Lost=>Err(()),
            State::Exited(code)=>Ok(Some(code)),
        }
    }
    spec fn post_wait(self)->Handle {
        if self.state==State::Running {
            let p=self.child();
            let pending=p.next==Ok(None);
            Handle{process:Some(Process{next:p.later,active:pending,checked:pending,..p}),
                state:match p.next {
                    Ok(None)=>State::Running,
                    Ok(Some(code))=>State::Exited(code),
                    Err(_)=>State::Lost,
                },..self}
        } else {self}
    }
    spec fn post_kill(self)->Handle {
        let q=self.post_wait();
        if self.status()==Ok(None) {
            Handle{process:Some(Process{sent:Ghost(q.child().sent@+1),checked:false,..q.child()}),..q}
        } else {q}
    }
    fn try_wait(&mut self)->(out:Wait)
        requires old(self).valid(),
        ensures final(self).valid(),out==old(self).status(),*final(self)==old(self).post_wait(),
                out==Ok(None) <==> final(self).state==State::Running,
    // WAIT
    fn kill(&mut self)->(out:Result<(),()>)
        requires old(self).valid(),
        ensures final(self).valid(),*final(self)==old(self).post_kill(),
            out==match old(self).status() {
                Ok(None)=>old(self).child().result,
                Ok(Some(_))=>Ok(()),
                Err(_)=>Err(()),
            },
            final(self).child().incarnation==old(self).child().incarnation,
            final(self).child().sent@==old(self).child().sent@+
                (if old(self).status()==Ok(None) {1nat} else {0nat}),
            old(self).state!=State::Running ==> *final(self)==*old(self),
    // KILL
    fn dispose(&mut self)->(out:Option<Process>)
        requires old(self).valid(),
        ensures ({
            let p=if old(self).kill_on_drop {old(self).post_kill()} else {*old(self)};
            let q=p.post_wait();
            &&& final(self).state==q.state
            &&& final(self).process.is_none()==out.is_some()
            &&& out.is_some()==(q.state==State::Running)
            &&& out.is_some() ==> out==q.process && out.unwrap().active
                && out.unwrap().incarnation==old(self).child().incarnation
            &&& out.is_none() ==> *final(self)==q && !q.child().active
        }),
    // DROP
}

// The reaper retains the unique process only for a pending wait. It can
// only own this incarnation after dispose removed the original handle.
fn retain_child(child:&mut Process)->(keep:bool)
    requires old(child).active,
    ensures keep==(old(child).next==Ok(None)),keep==final(child).active,
        final(child).sent==old(child).sent,
        final(child).incarnation==old(child).incarnation,
    // SWEEP

fn drop_and_sweep(h:&mut Handle)->(retained:Option<Process>)
    requires old(h).valid(),
    ensures ({
        let p=if old(h).kill_on_drop {old(h).post_kill()} else {*old(h)};
        let q=p.post_wait();
        &&& retained.is_some()==(q.state==State::Running && q.child().next==Ok(None))
        &&& retained.is_some() ==> !final(h).valid() && final(h).process.is_none()
            && retained.unwrap().active && retained.unwrap().incarnation==old(h).child().incarnation
            && retained.unwrap().sent==q.child().sent
        &&& final(h).valid() ==> final(h).state!=State::Running && retained.is_none()
    }),
{
    if let Some(mut process)=h.dispose() {
        if retain_child(&mut process) {return Some(process);}
    }
    None
}
}
