// Count the remaining visits for one *occurrence*. An unrelated removal
// of its byte ends this obligation, even if a producer immediately reuses it.
include!("idle_scan.rs");
mod visits {
    include!("../../ritsu/proofs/victim.rs");
    use vstd::bytes::*;
    use super::{Loop,Waiting,travel};
    include!("../../verus-memory/irc11/worker_rows.rs");
    include!("../../verus-memory/irc11/priority_rows.rs");
    verus! {
    spec fn left(peer:usize,lane:usize,workers:usize,lanes:usize,
        target:usize,goal:usize,pos:int)->int {
        cost(pos,workers as int * lanes,distance(offset(peer,lane,workers),
            offset(target,goal,workers),workers as int * lanes))
    }
    // One cursor move, including skipped self. At the target pair, an
    // available thief must win an oldest claim, or another consumer
    // must already have removed the occurrence. Extra concurrent cuts
    // at the same cursor cannot move a surviving occurrence right.
    fn visit(peer:usize,lane:usize,workers:usize,lanes:usize,
        target:usize,goal:usize,w:u64,v:u64,id:u8,
        Ghost(pos):Ghost<int>,Ghost(m):Ghost<Mutation>,
        Ghost(s):Ghost<Loop>,Ghost(t):Ghost<Loop>)->(out:(usize,usize,Ghost<int>))
        requires peer<workers,lane<lanes,target<workers,goal<lanes,
            id<7,0<=pos<rows(w).len()<=7,rows(w)[pos]==id,row_step(w,v,m),
            (peer,lane)==(target,goal) ==> priority(m) || took(w,m,id),
        ensures out.0<workers,out.1<lanes,
            0<left(peer,lane,workers,lanes,target,goal,pos)<=7*workers*lanes,
            travel(Waiting{clock:s,visits:left(peer,lane,workers,lanes,target,goal,pos) as nat},
                Waiting{clock:t,visits:if out.2@<0 {0nat} else {
                    left(out.0,out.1,workers,lanes,target,goal,out.2@) as nat}}),
            took(w,m,id) ==> out.2@ == -1,
            !took(w,m,id) ==> {
                &&& 0<=out.2@<rows(v).len()<=7
                &&& rows(v)[out.2@]==id
                &&& 0<left(out.0,out.1,workers,lanes,target,goal,out.2@)
                    <left(peer,lane,workers,lanes,target,goal,pos)<=7*workers*lanes
            },
    {
        let same=peer==target && lane==goal;
        let next=if same {
            let first=probe_lane(lane,0);
            assert(first==goal);
            next_victim(peer,lane,workers,lanes)
        } else {
            advance_towards(peer,lane,workers,lanes,target,goal)
        };
        let ghost after;
        proof {
            range(peer,lane,workers,lanes);
            range(next.0,next.1,workers,lanes);
            let total=workers as int * lanes;
            let to=offset(target,goal,workers);
            let old=distance(offset(peer,lane,workers),to,total);
            let new=distance(offset(next.0,next.1,workers),to,total);
            if took(w,m,id) {
                after= -1int;
                assert(0<=pos*total) by(nonlinear_arith) requires 0<=pos,0<total;
                assert((pos+1)*total<=7*total) by(nonlinear_arith) requires 0<=pos<7,0<total;
                assert((pos+1)*total==pos*total+total) by(nonlinear_arith);
            } else {
                after=survivor_step(w,v,m,id,pos);
                decrease(pos,after,total,old,new);
            }
            assert(7*total==7*workers*lanes) by(nonlinear_arith)
                requires total==workers as int * lanes;
        }
        (next.0,next.1,Ghost(after))
    }
    }
}

verus! {
struct Waiting {
    clock:Loop,
    visits:nat,
}

// A steal call visits at least one victim before returning. Later visits
// and concurrent removals can only reduce the remaining work further.
spec fn travel(s:Waiting,t:Waiting)->bool {
    &&& t.visits<=s.visits
    &&& s.visits>0 && s.clock.scans<t.clock.scans && !cfg!(lost_visit_control) ==> t.visits<s.visits
}
spec fn move_worker()->ActionPred<Waiting> {
    |s:Waiting,t:Waiting| pass(true)(s.clock,t.clock) && travel(s,t)
}
spec fn step()->ActionPred<Waiting> {
    |s:Waiting,t:Waiting| s==t || (run(true)(s.clock,t.clock) && travel(s,t))
}
spec fn effort(s:Waiting)->nat {
    if s.visits==0 {0nat} else {69*s.visits+rank(true,s.clock)}
}

proof fn advancing(s:Waiting,t:Waiting)
    requires s.clock.turn<32,step()(s,t),
    ensures t.clock.turn<32,effort(t)<=effort(s),
        move_worker()(s,t) && s.visits>0 ==> effort(t)<effort(s),
{
    if s.clock.scans==t.clock.scans {descent(true,s.clock,t.clock);}
}

spec fn limit(n:nat)->StatePred<Waiting> {
    |s:Waiting|s.clock.turn<32 && effort(s)<=n
}

proof fn removal(model:TempPred<Waiting>,visits:nat)
    requires model.entails(always(lift_action(step()))),
        model.entails(weak_fairness(move_worker())),
    ensures model.entails(lift_state(limit(69*visits+69)).leads_to(lift_state(limit(0)))),
        forall|s:Waiting|s.clock.turn<32 && s.visits<=visits ==> #[trigger] limit(69*visits+69)(s),
        forall|s:Waiting| #[trigger] limit(0)(s)==(s.clock.turn<32 && s.visits==0),
{
    let p=|n:nat|lift_state(limit(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=limit(n);
        let b=limit((n-1) as nat);
        let action=move_worker();
        assert forall|s:Waiting| #[trigger] a(s) implies enabled(action)(s) by {
            assert(action(s,Waiting{clock:Loop{scans:s.clock.scans+1,..s.clock},visits:0}));
        }
        assert forall|s:Waiting,t:Waiting|a(s) && #[trigger] step()(s,t)
            implies a(t) && (action(s,t) ==> b(t)) by {advancing(s,t);}
        wf1(model,step(),action,a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(69*visits+69).leads_to(p(0))));
}
}
