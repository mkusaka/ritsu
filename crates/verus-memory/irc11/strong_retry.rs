// Verify production retry decisions at the actual Err observation.
// The pinned wrapper's failure-value argument is deliberately unused.
include!("retry.rs");
include!("../src/strong_steps.rs");
include!("../src/strong_orders.rs");
include!("../src/commit.rs");
macro_rules! retain_order {
    ($retain:ident,$release:ident,$observe:ident,$read:ident) => {
        verus! {spec fn observe()->Ordering {Ordering::$observe}}
    };
}
strong_orders!(retain_order);
macro_rules! checked {
    (fn retained($n:ident:usize)->Option<usize> $body:block $unused:item) => {
        verus! {
            fn retained($n:usize)->(out:Option<usize>)
                ensures out.is_some()==(0<$n<usize::MAX),
                    out.is_some() ==> out.unwrap()==$n+1,
            $body
        }
    };
}
strong_steps!(checked);

verus! {
use retry::Attempt;
fn miss(mut previous:usize,actual:usize,Ghost(a):Ghost<Attempt<usize>>)->(out:usize)
    requires retry::missed(a),a.order==observe(),previous==a.expected,actual==a.actual,
        0<previous<usize::MAX,
    ensures out==a.actual,out!=a.expected,a.post==a.points,
{
    let failure:Result<usize,usize>=Err(actual);
    let result=retain_attempt!(previous,_next,failure);
    let copied=refresh_word!(previous,result.unwrap());
    assert(copied.is_none());
    previous
}

// Strong clones can retry only while the count is changing. The first
// miss advances beyond the value read by the initial Relaxed load.
spec fn initial(a:Attempt<usize>,points:AtomicPointsTo<usize>,before:ThreadView,
    loaded:ThreadView,acquire:ThreadView,time:nat,msg:ThreadView)->bool {
    &&& a.points.loc()==points.loc()
    &&& load_relaxed(points,before,loaded,acquire,a.expected,time,msg)
    &&& a.points.hist().get(time)==Some((a.expected,msg))
    &&& a.start.contains(loaded)
}
proof fn progress(xs:Seq<Attempt<usize>>,points:AtomicPointsTo<usize>,before:ThreadView,
    loaded:ThreadView,acquire:ThreadView,time:nat,msg:ThreadView,last:nat)
    requires xs.len()>0,retry::losses(xs,0,xs.len()-1),
        initial(xs[0],points,before,loaded,acquire,time,msg),
        forall|i:int|0<=i<xs.len() ==> #[trigger] xs[i].order==observe(),
        xs.last().points.hist().is_max_timestamp(last),
    ensures xs.len()<=last-time,xs.last().end.contains(loaded),
        xs.last().post==xs.last().points,
{
    let a=xs[0];
    a.points.get_timestamp_loc(points,loaded);
    a.points.get_timestamp_monotonic(a.start,loaded);
    assert(a.op.load_timestamp>time);
    retry::bounded(xs,0,xs.len()-1);
    retry::finite(xs,0,xs.len()-1,last);
    ThreadView::contains_trans(xs.last().end,a.start,loaded);
}
}

verus! {
fn won(mut previous:usize,Ghost(c):Ghost<Rmw<usize>>)
    requires valid(c),c.previous==previous,c.next==c.previous+1,c.previous>0,
{
    let success:Result<usize,usize>=Ok(previous);
    let result=retain_attempt!(previous,_next,success);
    let copied=refresh_word!(previous,result.unwrap());
    assert(copied==Some(c.previous));
}
}
