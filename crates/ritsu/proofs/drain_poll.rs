// Each observation records owner, reaper, outstanding and inner readiness.
include!("owner_exit.rs");
#[path = "../src/blocking/drain_poll.rs"]
mod drain_poll;

verus! {
type Observation = (bool,bool,usize,bool);

spec fn denied(o:Observation)->bool {
    self_wait(o.0, o.1, o.2)
}

// Count inner polls until rejection, readiness, or the end of the trace.
fn drain_history(events:&[Observation])->(out:(usize,Option<bool>))
    ensures out.0<=events.len(),
        out.1.is_none() ==> out.0==events.len(),
        out.1==Some(false) ==> out.0<events.len() && denied(events@[out.0 as int]),
        out.1==Some(true) ==> out.0>0 && events@[out.0-1].3,
        forall|i:int| 0<=i<out.0 ==> !denied(#[trigger] events@[i])
            && (events@[i].3 ==> i+1==out.0 && out.1==Some(true)),
{
    let mut i=0usize;
    while i<events.len()
        invariant i<=events.len(),
            forall|j:int| 0<=j<i ==> !denied(#[trigger] events@[j]) && !events@[j].3,
        decreases events.len()-i,
    {
        let o=events[i];
        let blocked=self_wait(o.0,o.1,o.2);
        let result=drain_poll::poll_unless_blocked(blocked,|| ->(ready:bool)
            requires !denied(o),
            ensures ready==o.3,
        {o.3});
        match result {
            None=>return (i,Some(false)),
            Some(true)=>return (i+1,Some(true)),
            Some(false)=>i+=1,
        }
    }
    (i,None)
}
}
