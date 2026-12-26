use vstd::prelude::*;
include!("../src/runtime/victim_steps.rs");
macro_rules! checked_victim {
    (fn next_victim($p:ident:usize,$l:ident:usize,$w:ident:usize,$n:ident:usize)->(usize,usize) $next:block
     fn probe_lane($f:ident:usize,$s:ident:usize)->usize $probe:block) => {
        verus! {
            fn next_victim($p:usize,$l:usize,$w:usize,$n:usize)->(out:(usize,usize))
                requires $p<$w, $l<$n,
                ensures out.0<$w, out.1<$n,
                    out.0==(if $p+1<$w {$p+1} else {0int}),
                    out.1==(if $p+1<$w {$l as int} else if $l+1<$n {$l+1} else {0int}),
            $next
            fn probe_lane($f:usize,$s:usize)->(out:usize)
                ensures out==(if $s==0 {$f as int} else if $s<=$f {$s-1} else {$s as int}),
            $probe
        }
    }
}
victim_steps!(checked_victim);
fn main() {}
verus! {
fn covers(first:usize,target:usize,lanes:usize,step:usize)->(out:usize)
    requires first<lanes,target<lanes,step<lanes,
    ensures out<lanes, out==target <==> step==(if target==first {0int}
        else if target<first {target+1} else {target as int}),
{
    probe_lane(first,step)
}
spec fn offset(peer:usize,lane:usize,workers:usize)->int {
    lane as int * workers + peer
}
proof fn range(peer:usize,lane:usize,workers:usize,lanes:usize)
    requires peer<workers, lane<lanes,
    ensures 0<=offset(peer,lane,workers)<workers as int*lanes,
{
    assert((lane as int+1)*workers<=lanes as int*workers) by(nonlinear_arith)
        requires lane<lanes,workers>0;
    assert((lane as int+1)*workers==lane as int*workers+workers) by(nonlinear_arith);
    assert(0<=lane as int*workers) by(nonlinear_arith) requires 0<=lane,0<=workers;
    assert(lanes as int*workers==workers as int*lanes) by(nonlinear_arith);
}
spec fn distance(now:int,target:int,total:int)->int {
    if now<=target {target-now} else {total-now+target}
}
// Visits count victims, including the skipped self entry. An early steal
// advances the cursor before returning, so no earlier victim can reset it.
fn advance_towards(peer:usize,lane:usize,workers:usize,lanes:usize,
                   target:usize,goal:usize)->(out:(usize,usize))
    requires peer<workers,lane<lanes,target<workers,goal<lanes,(peer,lane)!=(target,goal),
    ensures out.0<workers,out.1<lanes,
        0<=distance(offset(out.0,out.1,workers),offset(target,goal,workers),workers as int*lanes)
          <distance(offset(peer,lane,workers),offset(target,goal,workers),workers as int*lanes)
          <workers as int*lanes,
{
    let next=next_victim(peer,lane,workers,lanes);
    proof {
        range(peer,lane,workers,lanes);
        range(target,goal,workers,lanes);
        assert(lane as int*workers==workers as int*lane) by(nonlinear_arith);
        assert(goal as int*workers==workers as int*goal) by(nonlinear_arith);
        assert(lanes as int*workers==workers as int*lanes) by(nonlinear_arith);
        range(next.0,next.1,workers,lanes);
        if lane<goal { range(peer,lane,workers,goal); }
        if goal<lane { range(target,goal,workers,lane); }
        assert(offset(peer,lane,workers)!=offset(target,goal,workers));
        if peer+1==workers {
            if lane+1==lanes {assert(0int*workers==0) by(nonlinear_arith);}
            else {assert(next.1==lane+1);}
            assert((lane as int+1)*workers==lane as int*workers+workers) by(nonlinear_arith);
        }
        assert(offset(next.0,next.1,workers)==if offset(peer,lane,workers)+1==workers as int*lanes {
            0int
        } else {offset(peer,lane,workers)+1});
    }
    next
}

spec fn cost(position:int,total:int,remaining:int)->int {
    position*total + remaining + 1
}
proof fn decrease(position:int,after:int,total:int,left:int,right:int)
    requires 0<=after<=position<7, 0<=left<total,0<=right<total,
        after<position || right<left,
    ensures 0<cost(after,total,right)<cost(position,total,left)<=7*total,
{
    assert(0<=after*total) by(nonlinear_arith) requires 0<=after,0<total;
    assert((position+1)*total<=7*total) by(nonlinear_arith) requires 0<=position<7,0<total;
    assert((position+1)*total==position*total+total) by(nonlinear_arith);
    if after<position {
        assert((after+1)*total<=position*total) by(nonlinear_arith) requires after<position,0<total;
        assert((after+1)*total==after*total+total) by(nonlinear_arith);
    }
}
fn ordinary_visit(peer:usize,lane:usize,workers:usize,lanes:usize,
                  target:usize,goal:usize,Ghost(pos):Ghost<int>,Ghost(remaining):Ghost<int>)
    requires peer<workers,lane<lanes,target<workers,goal<lanes,(peer,lane)!=(target,goal),
        0<=remaining<=pos<7,
{
    let next=advance_towards(peer,lane,workers,lanes,target,goal);
    proof {
        let total=workers as int*lanes;
        let to=offset(target,goal,workers);
        let left=distance(offset(peer,lane,workers),to,total);
        let right=distance(offset(next.0,next.1,workers),to,total);
        decrease(pos,remaining,total,left,right);
    }
}
// An oldest claim for an earlier movable occurrence decreases the
// target's rank even if the cursor must travel a whole new circuit.
pub fn priority_visit(peer:usize,lane:usize,workers:usize,lanes:usize,Ghost(pos):Ghost<int>,Ghost(done):Ghost<bool>)
    requires peer<workers,lane<lanes,0<=pos<7,!done ==> 0<pos,
{
    let first=probe_lane(lane,0);
    assert(first==lane);
    let next=next_victim(peer,lane,workers,lanes);
    proof {
        let total=workers as int*lanes;
        range(peer,lane,workers,lanes);
        range(next.0,next.1,workers,lanes);
        let right=distance(offset(next.0,next.1,workers),offset(peer,lane,workers),total);
        if !done { decrease(pos,pos-1,total,0,right); }
    }
}
}
