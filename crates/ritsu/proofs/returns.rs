// Under the inbox lock live counts both pending and active reservations.
// Atomic swaps hand the lock holder exactly one batch of returned credits.
include!("../../verus-async/proofs/remote.rs");
include!("../src/runtime/return_steps.rs");
macro_rules! checked_returns {
    (fn admit_live($x:ident:&mut usize) $inc:block
     fn apply_returns($l:ident:&mut usize,$k:ident:usize) $body:block) => {
        verus! {
            pub(crate) fn admit_live($x:&mut usize)
                requires *old($x)<usize::MAX,
                ensures *final($x)==*old($x)+1,
            $inc
            pub(crate) fn apply_returns($l:&mut usize,$k:usize)
                requires $k <= *old($l),
                ensures *final($l) + $k == *old($l),
            $body
        }
    }
}
return_steps!(checked_returns);
verus! {
// A queued entry transferred to a thief never owns one of the pending
// source returns. Reconcile destination credits before authorizing it.
fn delayed_transfer(source:usize,destination:usize,src_returns:usize,dst_returns:usize,cap:usize)
    -> (out:(usize,usize))
    requires src_returns < source <= cap, dst_returns <= destination <= cap,
             destination - dst_returns < cap,
    ensures out.0 + src_returns + 1 == source, out.1 + dst_returns == destination,
            out.0 < cap, out.1 < cap,
{
    let mut src=source;
    let mut dst=destination;
    apply_returns(&mut dst,dst_returns);
    transfer_live(&mut src,&mut dst);
    assert(dst <= cap);
    apply_returns(&mut src,src_returns);
    apply_returns(&mut dst,1);
    (src,dst)
}

// The increment can race a drain. Pending credits cannot exceed the
// recorded count, even after a simultaneous source-side steal.
proof fn publication(live:nat, credits:nat, held:nat)
    requires live <= usize::MAX, live == credits + held, held > 0,
    ensures credits + 1 <= live, credits < usize::MAX,
            live == (credits+1) + (held-1),
            held > 1 ==> credits+1 <= live-1,
{}
}

// Interface between the iRC11 counter witness and the locked fleet.
// The sample may cover only a prefix. The exchange drains the full batch.
verus! {
pub open spec fn credited_cut(cap:usize,total:usize,selected:usize,sample:usize,
        seen:nat,posted:nat,after:usize,admitted:bool)->bool {
    &&& 0<selected<=sample<=total<=cap
    &&& seen>=posted
    &&& admitted && after+total==cap+1
}
}
