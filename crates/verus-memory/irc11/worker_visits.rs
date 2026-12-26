// One thief's service of a movable entry in another worker's lane.
// A probe is one victim visit, not a full scan. A tick closes an
// iteration and can occur with no visit when the local path wins.
include!("worker_priority.rs");

verus! {
#[derive(Clone,Copy)]
struct BusyFrame {
    turn:u8, warm:bool, draining:bool, visited:bool,
    peer:usize, lane:usize, end:Ghost<int>,
}
#[derive(Clone,Copy)]
struct Ring { workers:usize, lanes:usize, target:usize, goal:usize }

spec fn in_ring(s:BusyFrame,r:Ring)->bool {
    s.turn<32 && s.peer<r.workers && s.lane<r.lanes && r.target<r.workers && r.goal<r.lanes
}

spec fn delay(s:BusyFrame)->int {
    if s.visited {34int}
    else if s.turn==0 { if s.warm {1int} else {33int} }
    else if s.turn==1 && s.warm && s.draining {0int}
    else {33int-s.turn}
}

spec fn tick(s:BusyFrame,t:BusyFrame)->bool {
    &&& !t.visited && t.peer==s.peer && t.lane==s.lane
    &&& t.turn==if s.turn==31 {0int} else {s.turn+1}
    &&& t.warm==(s.warm || t.turn==0)
    &&& !s.visited ==> (!(s.turn==1 && s.draining && s.warm)
        && (s.turn==0 ==> t.draining))
}

spec fn target(s:BusyFrame,r:Ring)->bool {s.peer==r.target && s.lane==r.goal}
}

mod drive {
    use super::{BusyFrame,tick,delay};
    use vstd::prelude::*;
    include!("../../ritsu/proofs/support/idle_selectors.rs");
    verus! {
    // A successful tick without any steal call is possible on a full
    // scan only after a local hit. A preferred steal always probes.
    fn busy(s:BusyFrame,hinted:bool,hit:bool,Ghost(end):Ghost<int>)->(out:Option<BusyFrame>)
        requires s.turn<32,
        ensures out.is_some() ==> tick(s,out.unwrap()) && delay(out.unwrap())<delay(s),
            s.visited ==> out.is_some(),
            out.is_none() ==> (s.turn==0 && !hit || s.turn==1 && s.draining && s.warm),
    {
        let full=scan_peers(false,s.turn);
        let preferred=prefer_peer(false,s.turn,s.draining,s.warm);
        let scan=scan_local(full,s.draining,hinted);
        if !s.visited && (preferred || (full && !hit)) {return None;}
        let turn=next_turn(s.turn);
        let t=BusyFrame{turn,warm:s.warm || turn==0,draining:if scan {hit} else {s.draining},
            visited:false,end:Ghost(end),..s};
        Some(t)
    }
    }
}

mod cursor {
    use super::{BusyFrame,Ring,in_ring,target};
    include!("../../ritsu/proofs/victim.rs");
    verus! {
    pub(super) closed spec fn gap(s:BusyFrame,r:Ring)->int {
        distance(offset(s.peer,s.lane,r.workers),offset(r.target,r.goal,r.workers),
            r.workers as int*r.lanes)
    }
    pub(super) proof fn same_gap(s:BusyFrame,t:BusyFrame,r:Ring)
        requires s.peer==t.peer,s.lane==t.lane,
        ensures gap(s,r)==gap(t,r),
    {}
    pub(super) proof fn bounded(s:BusyFrame,r:Ring)
        requires in_ring(s,r),
        ensures 0<=gap(s,r)<r.workers as int*r.lanes,
    {
        range(s.peer,s.lane,r.workers,r.lanes);
        range(r.target,r.goal,r.workers,r.lanes);
    }
    pub(super) open spec fn probe(s:BusyFrame,t:BusyFrame,r:Ring)->bool {
        &&& t.visited && t.turn==s.turn && t.draining==s.draining && t.warm==s.warm
        &&& target(s,r) || gap(t,r)<gap(s,r)
    }
    fn visit(s:BusyFrame,r:Ring,Ghost(end):Ghost<int>)->(out:BusyFrame)
        requires in_ring(s,r),
        ensures in_ring(out,r),probe(s,out,r),
    {
        let first=probe_lane(s.lane,0);
        assert(first==s.lane);
        let (peer,lane)=if s.peer==r.target && s.lane==r.goal {
            next_victim(s.peer,s.lane,r.workers,r.lanes)
        } else {
            advance_towards(s.peer,s.lane,r.workers,r.lanes,r.target,r.goal)
        };
        BusyFrame{peer,lane,visited:true,end:Ghost(end),..s}
    }
    }
}

verus! {
// Distinct target probes must each cover a priority claim in their
// own time interval. Additional interference can only help the bound.
spec fn occasion(ops:Seq<Mutation>,s:BusyFrame,t:BusyFrame,r:Ring)->bool {
    &&& in_ring(s,r) && in_ring(t,r) && 0<=s.end@<=t.end@<ops.len()
    &&& tick(s,t) || (cursor::probe(s,t,r) && (target(s,r) && !cfg!(skip_priority_control) ==>
        exists|k:int|s.end@<k<=t.end@ && #[trigger] priority(ops[k])))
}

proof fn counted(ops:Seq<Mutation>,i:int,j:int,k:int)
    requires 0<=i<=j<=k<ops.len(),
    ensures priority_count(ops,i,j)<=priority_count(ops,i,k),
        (exists|u:int|j<u<=k && #[trigger] priority(ops[u]))
            ==> priority_count(ops,i,j)<priority_count(ops,i,k),
    decreases k-j,
{
    if j<k {
        counted(ops,i,j,k-1);
        if exists|u:int|j<u<=k && #[trigger] priority(ops[u]) {
            let u=choose|u:int|j<u<=k && #[trigger] priority(ops[u]);
            if u<k {assert(exists|v:int|j<v<=k-1 && #[trigger] priority(ops[v]));}
        }
    }
}

spec fn remaining(s:BusyFrame,r:Ring,n:nat)->int {
    (6int-n)*(r.workers as int*r.lanes)+cursor::gap(s,r)
}

spec fn allowance(s:BusyFrame,r:Ring,n:nat)->int {
    34*remaining(s,r,n)+delay(s)
}

proof fn range_service(s:BusyFrame,r:Ring,n:nat)
    requires in_ring(s,r),n<7,
    ensures 0<=allowance(s,r,n)<=238*(r.workers as int*r.lanes),
        !s.visited ==> allowance(s,r,n)<238*(r.workers as int*r.lanes),
{
    cursor::bounded(s,r);
    let total=r.workers as int*r.lanes;
    assert(0<total);
    assert(0<=(6int-n)*total<=6*total) by(nonlinear_arith)
        requires 0<=n<7,0<total;
}

proof fn spend(ops:Seq<Mutation>,i:int,s:BusyFrame,t:BusyFrame,r:Ring)
    requires occasion(ops,s,t,r),0<=i<=s.end@,
    ensures allowance(t,r,priority_count(ops,i,t.end@))+(if t.visited {0int} else {1int})
               <=allowance(s,r,priority_count(ops,i,s.end@)),
{
    counted(ops,i,s.end@,t.end@);
    let a=priority_count(ops,i,s.end@);
    let b=priority_count(ops,i,t.end@);
    let total=r.workers as int*r.lanes;
    cursor::bounded(s,r);
    cursor::bounded(t,r);
    assert(0<total);
    assert((6int-b)*total<=(6int-a)*total) by(nonlinear_arith)
        requires b>=a,0<total;
    if t.visited {
        if target(s,r) {
            assert(a<b);
            assert((6int-b)*total+total<=(6int-a)*total) by(nonlinear_arith)
                requires b>a,0<total;
        }
        assert(remaining(t,r,b)<remaining(s,r,a));
    } else {
        cursor::same_gap(s,t,r);
        assert(delay(t)<delay(s));
    }
}
}

verus! {
spec fn observed_ticks(fs:Seq<BusyFrame>,n:int)->int
    recommends 0<=n<fs.len()
    decreases n,
{
    if n<=0 {0} else {observed_ticks(fs,n-1)+if fs[n].visited {0int} else {1int}}
}
spec fn sequence(ops:Seq<Mutation>,fs:Seq<BusyFrame>,r:Ring)->bool {
    &&& fs.len()>0 && !fs[0].visited && in_ring(fs[0],r) && 0<=fs[0].end@<ops.len()
    &&& forall|j:int|0<j<fs.len() ==> #[trigger] occasion(ops,fs[j-1],fs[j],r)
}

proof fn prefix_ticks(ops:Seq<Mutation>,fs:Seq<BusyFrame>,r:Ring,n:int)
    requires sequence(ops,fs,r),0<=n<fs.len(),
    ensures in_ring(fs[n],r),0<=fs[0].end@<=fs[n].end@<ops.len(),
        observed_ticks(fs,n)+allowance(fs[n],r,priority_count(ops,fs[0].end@,fs[n].end@))
            <238*(r.workers as int*r.lanes),
    decreases n,
{
    if n==0 {
        range_service(fs[0],r,0);
    } else {
        prefix_ticks(ops,fs,r,n-1);
        spend(ops,fs[0].end@,fs[n-1],fs[n],r);
    }
}

// The service condition applies only to visits before removal. Subsequent
// probes can miss, for example if the whole lane becomes empty.
spec fn active_schedule(q:Seq<Rmw<u64>>,ops:Seq<Mutation>,fs:Seq<BusyFrame>,r:Ring,id:u8)->bool {
    &&& fs.len()>0 && !fs[0].visited && in_ring(fs[0],r)
    &&& 0<=fs[0].end@<=fs.last().end@<ops.len()
    &&& schedule(q,ops,fs[0].end@,fs.last().end@,id)
    &&& forall|j:int|0<j<fs.len() ==> 0<=#[trigger] fs[j].end@<=fs.last().end@
        && ((forall|k:int|fs[0].end@<k<=fs[j].end@ ==> !#[trigger] took(q[k].previous,ops[k],id))
            ==> occasion(ops,fs[j-1],fs[j],r))
}

proof fn busy_service(q:Seq<Rmw<u64>>,ops:Seq<Mutation>,fs:Seq<BusyFrame>,r:Ring,id:u8)
    requires active_schedule(q,ops,fs,r,id),
        observed_ticks(fs,fs.len()-1)>=238*(r.workers as int*r.lanes),
    ensures exists|k:int|fs[0].end@<k<=fs.last().end@ && #[trigger] took(q[k].previous,ops[k],id),
{
    let i=fs[0].end@;
    let j=fs.last().end@;
    if exists|k:int|i<k<=j && #[trigger] took(q[k].previous,ops[k],id) {return;}
    assert forall|k:int|0<k<fs.len() implies #[trigger] occasion(ops,fs[k-1],fs[k],r) by {
        assert(fs[k].end@<=j);
    }
    prefix_ticks(ops,fs,r,fs.len()-1);
    if priority_count(ops,i,j)<7 {
        range_service(fs.last(),r,priority_count(ops,i,j));
    }
    seven_priority_claims(q,ops,i,j,id);
}
}
