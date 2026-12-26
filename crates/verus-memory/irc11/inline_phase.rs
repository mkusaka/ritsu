include!("inline_history.rs");
include!("../proofs/support/slot_phase.rs");
verus! {
// One cell's history projected from ledger cuts. Cuts on a different
// cell and losing probes leave this history unchanged.
struct Snapshot {
    phase:Phase,
    tag:Publish,
}
spec fn consistent(s:Snapshot)->bool {
    &&& committed(s.tag)
    &&& s.tag.after.hist().is_max_timestamp(s.tag.time)
    &&& s.tag.value==orders::state(resident(s.phase)).1
}
spec fn related(a:Snapshot,b:Snapshot,action:Option<Event>)->bool {
    match action {
        None=>(slot_step(a.phase,b.phase) || a.phase==b.phase)
            && a.tag==b.tag && resident(a.phase)==resident(b.phase),
        Some(e)=>{
            &&& slot_step(a.phase,b.phase)
            &&& routed_probe(e) && e.from==a.tag && e.to==b.tag
            &&& if e.push {a.phase==Phase::Reserved} else {a.phase==Phase::Claimed}
        },
    }
}

proof fn refine(a:Snapshot,b:Snapshot,action:Option<Event>)
    requires consistent(a),related(a,b,action),
    ensures consistent(b),b.tag.time>=a.tag.time,
        match action {
            None=>b.tag==a.tag,
            Some(e)=>accepted(e.op,e.from,e.push) && b.tag.time>=a.tag.time+2,
        },
{
    if let Some(e)=action {
        assert(resident(a.phase)==!e.push);
        assert(resident(b.phase)==e.push);
        orders::dual(e.push);
        transition(e);
    }
}

proof fn run(xs:Seq<Snapshot>,actions:Seq<Option<Event>>,n:int)
    requires 0<=n<xs.len(),n<=actions.len(),consistent(xs[0]),
        forall|k:int|0<=k<n ==> related(xs[k],xs[k+1],#[trigger] actions[k]),
    ensures consistent(xs[n]),xs[n].tag.time>=xs[0].tag.time,
        forall|k:int|0<=k<n ==> match #[trigger] actions[k] {
            None=>xs[k].tag==xs[k+1].tag,
            Some(e)=>accepted(e.op,e.from,e.push) && xs[k+1].tag.time>=xs[k].tag.time+2,
        },
    decreases n,
{
    if n>0 {
        run(xs,actions,n-1);
        refine(xs[n-1],xs[n],actions[n-1]);
    }
}
}
