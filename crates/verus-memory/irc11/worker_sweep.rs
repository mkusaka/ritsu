// Owner::drop resumes its lane cursor after each successful pop.
// On a closed inbox there are at most seven complete sweeps with
// removals, then one final empty sweep.
include!("worker_owner.rs");
verus! {
struct Sweep {
    sizes:Seq<nat>,
    cursor:int,
}
spec fn bounded_lanes(s:Sweep)->bool {
    &&& 0<=s.cursor<s.sizes.len()
    &&& forall|k:int|0<=k<s.sizes.len() ==> #[trigger] s.sizes[k]<=7
}
spec fn probe_distance(s:Sweep,k:int)->int {
    if s.cursor<=k {k-s.cursor} else {s.sizes.len()-s.cursor+k}
}
spec fn probes_left(s:Sweep,k:int)->int {
    if s.sizes[k]==0 {0} else {(s.sizes[k]-1)*s.sizes.len()+probe_distance(s,k)+1}
}
spec fn visited(s:Sweep,t:Sweep)->bool {
    let n=s.sizes[s.cursor];
    &&& t.cursor==if s.cursor+1==s.sizes.len() {0int} else {s.cursor+1}
    &&& t.sizes==if n==0 {s.sizes} else {s.sizes.update(s.cursor,(n-1) as nat)}
}
spec fn view_after(s:Sweep,next:usize,popped:bool)->Sweep {
    Sweep{cursor:next as int,sizes:if popped {
        s.sizes.update(s.cursor,(s.sizes[s.cursor]-1) as nat)
    } else {s.sizes}}
}

fn sweep_probe(b:[u8;8],current:u64,cursor:usize,lanes:usize,
        Ghost(p):Ghost<pick::Board>,Ghost(s):Ghost<Sweep>)->(out:(usize,Option<u8>,u64))
    requires bounded_lanes(s),cursor==s.cursor,lanes==s.sizes.len(),
        pick::live(b,p),pick::sealed(b),current==vstd::bytes::spec_u64_from_le_bytes(b@),
        s.sizes[s.cursor]==rows(current).len(),
    ensures visited(s,view_after(s,out.0,out.1.is_some())),
        out.1.is_some()==(s.sizes[s.cursor]>0),
        out.1.is_some() ==> rows(out.2).len()+1==s.sizes[s.cursor],
{
    let advanced=routes::advance(cursor,lanes);
    let (word,result)=closed_pop(b,Ok(current),Ghost(p));
    let answer=result.unwrap();
    let next=if cfg!(restart_sweep_control) && answer.is_some() {0usize} else {advanced};
    (next,answer,word)
}

proof fn bounded_cost(s:Sweep,k:int)
    requires bounded_lanes(s),0<=k<s.sizes.len(),
    ensures 0<=probes_left(s,k)<=7*s.sizes.len(),
        probes_left(s,k)==0 <==> s.sizes[k]==0,
{
    let n=s.sizes[k];
    let size=s.sizes.len();
    if n>0 {
        assert(0<=(n-1)*size<=6*size) by(nonlinear_arith) requires 1<=n<=7,size>=1;
    }
}
proof fn probe_progress(s:Sweep,t:Sweep,k:int)
    requires bounded_lanes(s),visited(s,t),0<=k<s.sizes.len(),
    ensures bounded_lanes(t),t.sizes.len()==s.sizes.len(),
        probes_left(t,k)==if s.sizes[k]==0 {0int} else {probes_left(s,k)-1},
{
    assert forall|i:int|0<=i<t.sizes.len() implies #[trigger] t.sizes[i]<=7 by {
        assert(s.sizes[i]<=7);
    }
    if s.cursor==k {
        let n=s.sizes[k];
        let size=s.sizes.len();
        assert(probe_distance(s,k)==0 && probe_distance(t,k)==size-1);
        if n==1 {
            assert((n-1)*size==0) by(nonlinear_arith) requires n==1;
            assert(probes_left(s,k)==1);
        } else if n>1 {
            assert(t.sizes[k]==n-1);
            assert((t.sizes[k]-1)*t.sizes.len()+size==(n-1)*size) by(nonlinear_arith)
                requires t.sizes[k]==n-1,t.sizes.len()==size;
        }
    } else {
        assert(t.sizes[k]==s.sizes[k]);
        assert(probe_distance(t,k)+1==probe_distance(s,k));
    }
}

spec fn sweep_prefix(h:Seq<Sweep>,j:int)->bool {
    &&& 0<=j<h.len() && bounded_lanes(h[0])
    &&& forall|i:int|0<=i<j ==> #[trigger] visited(h[i],h[i+1])
}
proof fn residual(h:Seq<Sweep>,j:int,k:int)
    requires sweep_prefix(h,j),0<=k<h[0].sizes.len(),
    ensures bounded_lanes(h[j]),h[j].sizes.len()==h[0].sizes.len(),
        probes_left(h[j],k)==if j>=probes_left(h[0],k) {0int} else {probes_left(h[0],k)-j},
    decreases j,
{
    if j>0 {
        residual(h,j-1,k);
        let i=j-1;
        assert(visited(h[i],h[i+1]));
        bounded_cost(h[j-1],k);
        probe_progress(h[j-1],h[j],k);
    } else {bounded_cost(h[0],k);}
}
proof fn seven_sweeps(h:Seq<Sweep>,j:int)
    requires sweep_prefix(h,j),j>=7*h[0].sizes.len(),
    ensures h[j].sizes.len()==h[0].sizes.len(),
        forall|k:int|0<=k<h[j].sizes.len() ==> #[trigger] h[j].sizes[k]==0,
{
    residual(h,j,0);
    assert forall|k:int|0<=k<h[j].sizes.len() implies #[trigger] h[j].sizes[k]==0 by {
        bounded_cost(h[0],k);
        residual(h,j,k);
        bounded_cost(h[j],k);
    }
}
}
