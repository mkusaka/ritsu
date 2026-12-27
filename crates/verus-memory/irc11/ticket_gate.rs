// A live worker's notification gate and its packed ticket FIFO have
// separate modification orders. Only the first wake publishes a byte.
include!("inline.rs");
include!("../../ritsu/src/ticket_owner.rs");
macro_rules! ordering_spec {
    ($w:ident,$b:ident,$r:ident) => {
        verus! {
            spec fn wake_order()->Ordering {Ordering::$w}
            spec fn begin_order()->Ordering {
                if cfg!(ticket_relaxed_control) {Ordering::Relaxed} else {Ordering::$b}
            }
            spec fn retire_order()->Ordering {Ordering::$r}
        }
    };
}
worker_gate_orders!(ordering_spec);
macro_rules! gate_spec {
    ($i:item $q:item $r:item
     fn publish_wake($p:ident:u8)->bool $wake:block
     fn quarantine($v:ident:u8)->bool $drain:block) => {
        verus! {
            $i $q $r
            spec fn publishes($p:u8)->bool $wake
            spec fn debt($v:u8)->bool $drain
        }
    }
}
gate_steps!(gate_spec);

verus! {
spec fn signal(c:Rmw<u8>)->bool {
    c.order==wake_order() && c.next==c.previous|QUEUED
}
spec fn burst(g:Seq<Rmw<u8>>,first:int,last:int)->bool {
    &&& chain(g,first,last)
    &&& first<last
    &&& g[first].previous==IDLE
    &&& forall|k:int|first<=k<last ==> signal(#[trigger] g[k])
}

// Include repeated fetch_or operations that write back an unchanged
// byte. Each carries a view, but exactly one obtains publication rights.
proof fn unique_claim(g:Seq<Rmw<u8>>,first:int,last:int)
    requires burst(g,first,last),
    ensures g[last].previous==QUEUED,
        forall|k:int|first<=k<last ==> (publishes(#[trigger] g[k].previous) <==> k==first),
    decreases last-first,
{
    reveal(linked);
    link(g[last-1],g[last]);
    if first+1<last {
        unique_claim(g,first,last-1);
    }
    let prev=g[last-1].previous;
    assert(signal(g[last-1]));
    assert((prev|1u8)==1u8) by(bit_vector) requires prev<=1u8;
    assert forall|k:int|first<=k<last implies (publishes(#[trigger] g[k].previous) <==> k==first) by {
        if k<last-1 {assert(publishes(g[k].previous) <==> k==first);}
    }
}

proof fn merged(g:Seq<Rmw<u8>>,publisher:int,begin:int)
    requires chain(g,publisher,begin),publisher<begin,
        g[publisher].order==wake_order(),g[begin].order==begin_order(),
    ensures g[begin].end.contains(g[publisher].start),
{
    if receives(g[begin]) {visible(g,publisher,begin);}
}

// The FIFO can only carry the first producer's view. The later gate
// swap is the acquisition point for every coalesced producer as well.
proof fn owner_begin(g:Seq<Rmw<u8>>,first:int,last:int,q:Seq<Rmw<u64>>,put:int,take:int)
    requires burst(g,first,last),g[last].order==begin_order(),g[last].next==IDLE,
        chain(q,put,take),put<take,q[put].order==commit(),q[take].order==commit(),
        q[put].start.contains(g[first].end),g[last].start.contains(q[take].end),
    ensures g[last].previous==QUEUED,g[last].start.contains(g[first].end),
        forall|k:int|first<=k<last ==> #[trigger] g[last].end.contains(g[k].start),
{
    unique_claim(g,first,last);
    published(q,put,take,g[first].end);
    ThreadView::contains_trans(g[last].start,q[take].end,g[first].end);
    reveal(linked);
    assert forall|k:int|first<=k<last implies #[trigger] g[last].end.contains(g[k].start) by {
        merged(g,k,last);
    }
}

// Retirement also consumes the burst. An in-flight publication may
// reach the FIFO later. The byte still has to be drained before reuse.
proof fn retire_owed(g:Seq<Rmw<u8>>,first:int,last:int)
    requires burst(g,first,last),g[last].order==retire_order(),g[last].next==RETIRED,
    ensures debt(g[last].previous),g[last].end.contains(g[first].start),
{
    unique_claim(g,first,last);
    reveal(linked);
    visible(g,first,last);
}

proof fn no_revival(g:Seq<Rmw<u8>>,retire:int,last:int)
    requires chain(g,retire,last),retire<last,g[retire].next==RETIRED,
        g[retire].order==retire_order(),
        forall|k:int|retire<k<=last ==> signal(#[trigger] g[k]),
    ensures !publishes(g[last].previous),g[last].next==3,g[last].end.contains(g[retire].start),
    decreases last-retire,
{
    reveal(linked);
    if retire+1<last {no_revival(g,retire,last-1);}
    link(g[last-1],g[last]);
    assert(signal(g[last]));
    let prior=g[last].previous;
    assert((prior|1u8)==3u8) by(bit_vector) requires 2u8<=prior<=3u8;
    visible(g,retire,last);
}
}

include!("../proofs/support/marks.rs");
