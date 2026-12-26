// Once the seal exists, subsequent returned-credit writes can grow
// without bound. They cannot fund a second open-mask retry.
include!("box_mask.rs");
verus! {
type Failure=retry::Attempt<u8>;
spec fn observation(a:Failure,seal:Rmw<u8>,m:Seq<Rmw<u8>>)->bool {
    &&& chain(m,0,m.len()-1) && m[0]==seal
    &&& seal.next==seal.previous | 128u8 && seal.order==recycle_order()
    &&& seal.before.hist().is_max_timestamp(seal.op.load_timestamp)
    &&& forall|k:int|0<k<m.len() ==> mask_write(#[trigger] m[k])
    &&& retry::missed(a) && a.order==inspect() && 0<a.expected<128
    &&& m.last().after.hist().get(a.op.load_timestamp)==Some((a.actual,a.op.load_message_view))
}
spec fn budget(a:Failure,seal:Rmw<u8>)->nat {
    if 0<a.actual<128 && a.op.load_timestamp<=seal.op.load_timestamp {(seal.op.load_timestamp+1-a.op.load_timestamp) as nat} else {0nat}
}

proof fn progress(a:Failure,b:Failure,seal:Rmw<u8>,m:Seq<Rmw<u8>>,n:Seq<Rmw<u8>>)
    requires observation(a,seal,m),observation(b,seal,n),retry::refresh(a,b),
    ensures budget(b,seal)<budget(a,seal),a.op.load_timestamp<=seal.op.load_timestamp,
{
    if a.op.load_timestamp>seal.op.load_timestamp {
        closed_value(m,0,m.len()-1,a.op.load_timestamp,a.actual,a.op.load_message_view);
        assert(false);
    }
    retry::fresh(a,b);
}

// Each finite extension can supply a different prefix ending anywhere
// after the seal. No last timestamp or global quiescence is assumed.
proof fn bounded(xs:Seq<Failure>,m:Seq<Seq<Rmw<u8>>>,seal:Rmw<u8>,j:int)
    requires retry::losses(xs,0,j),j<m.len(),
        forall|i:int|0<=i<=j ==> observation(#[trigger] xs[i],seal,m[i]),
    ensures budget(xs[j],seal)+j<=budget(xs[0],seal),
    decreases j,
{
    if j>0 {
        bounded(xs,m,seal,j-1);
        progress(xs[j-1],xs[j],seal,m[j-1],m[j]);
    }
}

proof fn finite(xs:spec_fn(nat)->Failure,m:spec_fn(nat)->Seq<Rmw<u8>>,seal:Rmw<u8>,i:nat)->(end:nat)
    requires observation(xs(i),seal,m(i)),
    ensures i<=end<=i+budget(xs(i),seal),observation(xs(end),seal,m(end)),
        !observation(xs(end+1),seal,m(end+1)) || !retry::refresh(xs(end),xs(end+1)),
    decreases budget(xs(i),seal),
{
    if observation(xs(i+1),seal,m(i+1)) && retry::refresh(xs(i),xs(i+1)) {
        progress(xs(i),xs(i+1),seal,m(i),m(i+1));
        finite(xs,m,seal,i+1)
    } else {i}
}
}
