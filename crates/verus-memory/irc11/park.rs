// The Parker signal is a single RMW modification order. Other publishers
// can replace SIGNAL with SIGNAL before either consumer operation runs.
include!("queue.rs");
include!("../../ritsu/src/primitives/park_steps.rs");
macro_rules! checked_parking {
    ($i:item $s:item $w:item
     fn consumed($p:ident:u8)->bool $claim:block
     fn must_notify($q:ident:u8)->bool $notify:block) => {
        verus! {
            $i $s $w
            fn consumed($p:u8)->(out:bool)
                ensures out==($p==SIGNAL),
            $claim
            fn must_notify($q:u8)->(out:bool)
                ensures out==($q==WAITING),
            $notify
        }
    }
}
park_steps!(checked_parking);

verus! {
spec fn consuming_order()->Ordering {
    if cfg!(park_relaxed_control) {Ordering::Relaxed} else {Ordering::Acquire}
}

// Both the fast fetch_sub from SIGNAL and the slow final swap to IDLE
// observe the latest signal. Every coalesced release contributes its
// publishing thread view to the consumer's view.
proof fn merged_visibility(cuts:Seq<Rmw<u8>>,first:int,last:int)
    requires chain(cuts,first,last),first<last,
        forall|k:int|first<=k<last ==> #[trigger] cuts[k].order==Ordering::Release
            && cuts[k].next==SIGNAL,
        cuts[last].order==consuming_order(),cuts[last].next==IDLE,
    ensures cuts[last].previous==SIGNAL,
        forall|k:int|first<=k<last ==> #[trigger] cuts[last].end.contains(cuts[k].start),
{
    reveal(linked);
    link(cuts[last-1],cuts[last]);
    assert forall|k:int|first<=k<last implies #[trigger] cuts[last].end.contains(cuts[k].start) by {
        assert(chain(cuts,k,last));
        if receives(cuts[last]) { visible(cuts,k,last); }
    }
}

// Registration is an Acquire fetch_sub from IDLE to WAITING. If a
// publisher wins the next modification, it must observe the registration
// and take the wake path. Repeated publishers need no second wake.
proof fn observed_registration(claim:Rmw<u8>,publish:Rmw<u8>,repeat:Rmw<u8>)
    requires valid(claim),valid(publish),valid(repeat),
        adjacent(claim,publish),adjacent(publish,repeat),
        claim.previous==IDLE,claim.next==WAITING,claim.order==Ordering::Acquire,
        publish.next==SIGNAL,publish.order==Ordering::Release,
        repeat.next==SIGNAL,repeat.order==Ordering::Release,
    ensures publish.previous==WAITING,repeat.previous==SIGNAL,
{
    link(claim,publish);
    link(publish,repeat);
}
}
