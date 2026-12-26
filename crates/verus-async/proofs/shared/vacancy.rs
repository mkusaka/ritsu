// A snapshot detached by final shutdown. A queued callback is owned by
// the detached map. A ready one owes a fresh scan or cancellation.
verus! {
pub struct Batch {
    pub queued:Set<u64>,
    pub ready:Set<u64>,
}

pub open spec fn detached(keys:Set<u64>)->Batch {
    Batch{queued:keys,ready:Set::empty()}
}

pub open spec fn separate(s:Batch)->bool {
    s.queued.disjoint(s.ready)
}

pub open spec fn dispatch(s:Batch,id:u64)->Batch {
    Batch{queued:if cfg!(repeat_detached_control) {s.queued} else {s.queued.remove(id)},
        ready:s.ready.insert(id)}
}

pub open spec fn finished(s:Batch,id:u64)->Batch {
    Batch{ready:s.ready.remove(id),..s}
}

pub open spec fn progress(s:Batch,t:Batch)->bool {
    exists|id:u64| (#[trigger] s.queued.contains(id) && t==dispatch(s,id))
        || (#[trigger] s.ready.contains(id) && t==finished(s,id))
}

pub open spec fn debt(s:Batch)->nat {
    2*s.queued.len()+s.ready.len()
}

pub proof fn pay(s:Batch,t:Batch)
    requires separate(s),progress(s,t),
    ensures separate(t),debt(t)+1==debt(s),t.queued.subset_of(s.queued),
        t.queued.union(t.ready).subset_of(s.queued.union(s.ready)),
{
    let id=choose|id:u64| (#[trigger] s.queued.contains(id) && t==dispatch(s,id))
        || (#[trigger] s.ready.contains(id) && t==finished(s,id));
    if s.queued.contains(id) {
        assert(!s.ready.contains(id));
    }
}
}

// One release, with arbitrary cancellations among the finite cohort.
// Selecting a parked ticket removes it before calling its waker.
verus! {
pub enum Relay {
    Owed(nat),
    Chosen(nat),
    Claimed,
}

pub open spec fn line(n:nat,selected:bool)->Relay {
    if selected {Relay::Chosen(n)} else {Relay::Owed(n)}
}

pub open spec fn forward_step(s:Relay,t:Relay)->bool {
    match s {
        Relay::Owed(n)=>n>0 && (t==Relay::Chosen((n-1) as nat) || t==Relay::Owed((n-1) as nat)),
        Relay::Chosen(n)=>t==Relay::Claimed || t==Relay::Owed(n)
            || (n>0 && t==Relay::Chosen((n-1) as nat))
            || (cfg!(lost_forward_control) && t==s),
        Relay::Claimed=>false,
    }
}

pub open spec fn remaining(s:Relay)->nat {
    match s {Relay::Owed(n)=>2*n,Relay::Chosen(n)=>2*n+1,Relay::Claimed=>0}
}
pub proof fn relay_decreases(s:Relay,t:Relay)
    requires forward_step(s,t),
    ensures remaining(t)<remaining(s),
{
    match s { Relay::Owed(_)=>{},Relay::Chosen(_)=>{},Relay::Claimed=>{} }
}
}
