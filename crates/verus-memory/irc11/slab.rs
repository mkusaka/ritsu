// Logical retirement authorizes removing the arena entry. Destruction
// still requires the last physical node credit. These are distinct
// orders, since a prior releasing group can pause before dropping Node.
include!("retry.rs");
include!("../src/count_steps.rs");

macro_rules! checked_count {
    (fn increment($m:ident:usize)->Option<usize> $inc:block
     fn decrement($n:ident:usize)->Option<usize> $dec:block
     fn release_right<T>($p:ident:usize,$k:ident:T)->Option<T> $body:block) => {
        verus! {
            fn increment($m:usize)->(out:Option<usize>)
                ensures out.is_some()==(0<$m<usize::MAX),out.is_some() ==> out.unwrap()==$m+1,
            $inc
            fn decrement($n:usize)->(out:Option<usize>)
                ensures out.is_some()==($n>0),out.is_some() ==> out.unwrap()+1==$n,
            $dec
            fn release_right<T>($p:usize,$k:T)->(out:Option<T>)
                ensures out==if $p==1 {Some($k)} else {None},
            $body
        }
    };
}
count_steps!(checked_count);

verus! {
spec fn retiring(cuts:Seq<Rmw<usize>>,retire:int,last:int)->bool {
    &&& chain(cuts,retire,last)
    &&& forall |k:int|retire<=k<=last ==> #[trigger] cuts[k].order==Ordering::AcqRel
        && cuts[k].previous==cuts[k].next+1
}

proof fn remaining(cuts:Seq<Rmw<usize>>,retire:int,last:int)
    requires retiring(cuts,retire,last),
    ensures cuts[last].next+(last-retire)==cuts[retire].next,
        cuts[last].op.load_timestamp==cuts[retire].op.load_timestamp+(last-retire),
        forall |i:int|retire<=i<last ==> #[trigger] cuts[i].previous>1,
    decreases last-retire,
{
    reveal(linked);
    if retire<last {
        remaining(cuts,retire,last-1);
        link(cuts[last-1],cuts[last]);
    }
}

// Only the final success can authorize removing this key.
fn decide<K>(previous:usize,key:K,Ghost(cuts):Ghost<Seq<Rmw<usize>>>,
    Ghost(retire):Ghost<int>,Ghost(last):Ghost<int>)->(out:Option<K>)
    requires retiring(cuts,retire,last),previous==cuts[last].previous,
    ensures out==if last-retire==cuts[retire].next {Some(key)} else {None},
        out.is_some() ==> cuts[last].next==0,
{
    proof {remaining(cuts,retire,last); assert(cuts[last].order==Ordering::AcqRel);}
    let next=decrement(previous).unwrap();
    assert(next==cuts[last].next);
    release_right(previous,key)
}

// Count only failures whose reads already observe retirement or a
// later update. An earlier stale prefix may have included acquisitions.
proof fn bounded_after_retirement(
    cuts:Seq<Rmw<usize>>,retire:int,last:int,
    xs:Seq<retry::Attempt<usize>>,i:int,j:int,
)
    requires retiring(cuts,retire,last),retry::losses(xs,i,j),
        xs[i].op.load_timestamp>=cuts[retire].op.load_timestamp+1,
        xs[j].points==cuts[last].after,
        cuts[last].after.hist().is_max_timestamp(cuts[last].op.load_timestamp+1),
    ensures j-i<=cuts[retire].next,
{
    remaining(cuts,retire,last);
    retry::finite(xs,i,j,cuts[last].op.load_timestamp+1);
}

proof fn acquire_span(cuts:Seq<Rmw<usize>>,a:int,b:int)
    requires chain(cuts,a,b),cuts[a].order==Ordering::AcqRel,cuts[b].order==Ordering::AcqRel,
    ensures cuts[b].end.contains(cuts[a].start),
{
    if a<b {
        visible(cuts,a,b);
    } else {
        reveal(linked);
        let c=cuts[a];
        ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
    }
}

// A logical release can itself be the final group. Removing
// the arena entry then releases one physical credit. Another delayed
// owner may perform the final physical release. Both cases acquire the
// earlier claim's view before the payload destructor runs.
#[verifier::spinoff_prover]
proof fn node_destruction(
    groups:Seq<Rmw<usize>>,claim:int,zero:int,
    nodes:Seq<Rmw<usize>>,remove:int,destroy:int,
    observed:ThreadView,
)
    requires chain(groups,claim,zero),
        groups[claim].order==Ordering::AcqRel,groups[claim].start.contains(observed),
        groups[zero].order==if cfg!(slab_relaxed_control) {Ordering::Release} else {Ordering::AcqRel},
        groups[zero].previous==1,groups[zero].next==0,
        chain(nodes,remove,destroy),
        nodes[remove].start.contains(groups[zero].end),nodes[remove].order==Ordering::AcqRel,
        nodes[remove].previous==nodes[remove].next+1,
        nodes[destroy].order==Ordering::AcqRel,nodes[destroy].previous==1,nodes[destroy].next==0,
    ensures nodes[destroy].end.contains(observed),
{
    if groups[zero].order==Ordering::AcqRel {
        acquire_span(groups,claim,zero);
        let start=nodes[remove].start;
        ThreadView::contains_trans(start,groups[zero].end,groups[claim].start);
        ThreadView::contains_trans(start,groups[claim].start,observed);
        acquire_span(nodes,remove,destroy);
        ThreadView::contains_trans(nodes[destroy].end,start,observed);
    }
}
}

include!("../src/commit.rs");
include!("../src/slab_header.rs");
#[allow(unused_macros)]
mod production {
use super::*;
include!("../src/group_steps.rs");
macro_rules! orders {
    ($read:ident,$claim:ident,$release:ident,$node:item) => {
        verus! {
            spec fn read()->Ordering {Ordering::$read}
            spec fn debit()->Ordering {Ordering::$release}
        }
    };
}
slab_header!(orders);
verus! {
fn refresh(mut seen:usize,actual:usize,Ghost(a):Ghost<retry::Attempt<usize>>)->(out:usize)
    requires retry::missed(a),a.order==read(),seen==a.expected,actual==a.actual,
        seen>0,a.points.hist().get(a.op.load_timestamp).unwrap().0>0,
    ensures out==a.actual,out>0,out!=a.expected,a.points==a.post,
{
    let failed:Result<usize,usize>=Err(actual);
    let result=group_update!(seen,decrement,_next,failed);
    let done=refresh_word!(seen,result.unwrap());
    assert(done.is_none());
    seen
}

fn release<K>(mut seen:usize,key:K,Ghost(c):Ghost<Rmw<usize>>)->(out:Option<K>)
    requires valid(c),c.previous==seen,c.previous==c.next+1,c.order==debit(),
    ensures out==if c.next==0 {Some(key)} else {None},c.end.contains(c.start),
{
    let won:Result<usize,usize>=Ok(seen);
    let result=group_update!(seen,decrement,_next,won);
    let previous=refresh_word!(seen,result.unwrap()).unwrap();
    proof {
        ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
    }
    release_right(previous,key)
}
}
}
