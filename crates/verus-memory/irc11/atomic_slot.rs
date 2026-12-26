// AtomicSlot is single-attempt. Only the winning CAS accesses the cell.
// The store publishes the completed replacement to the next owner.
include!("transport.rs");
#[allow(unused_macros)]
mod orders {
use super::*;
include!("../src/atomic_slot_steps.rs");
macro_rules! slot_orders {
    ($empty:item $full:item $busy:item
    fn exchange(&$this:ident,$next:ident:Option<T>)->Result<Option<T>,Option<T>> {
        let ($expected:ident,$after:ident)=if $value_tag:ident.is_some() {(EMPTY,FULL)} else {(FULL,EMPTY)};
        let $claim:ident=$cas:ident.state.compare_exchange($before:ident,BUSY,Ordering::$win:ident,Ordering::$miss:ident);
        if $failed:ident.is_err(){return Err($reject:ident);}
        let $prior:ident=unsafe { replace_cell(&$cell:ident.data,$value:ident) };
        $publish:ident.state.store($state:ident,Ordering::$publish_order:ident);
        Ok($result:ident)
    }) => {
        verus! {
            $empty $full $busy
            pub(super) open spec fn win()->Ordering {Ordering::$win}
            pub(super) open spec fn miss()->Ordering {Ordering::$miss}
            pub(super) open spec fn publish()->Ordering {Ordering::$publish_order}
            pub(super) closed spec fn state(push:bool)->(u8,u8) {
                if push {(EMPTY,FULL)} else {(FULL,EMPTY)}
            }
            pub(super) proof fn state_pair(push:bool)
                ensures state(push)==if push {(0u8,1u8)} else {(1u8,0u8)},
            {}
            pub(super) proof fn dual(push:bool)
                ensures state(push).0==state(!push).1, state(push).0!=state(push).1,
            {}
            pub(super) closed spec fn busy()->u8 {BUSY}
        }
    };
}
atomic_slot_steps!(slot_orders);
}

verus! {
struct Publish {
    before:AtomicPointsTo<u8>,
    after:AtomicPointsTo<u8>,
    start:ThreadView,
    end:ThreadView,
    release:ThreadView,
    msg:ThreadView,
    time:nat,
    value:u8,
}
spec fn committed(a:Publish)->bool {
    match orders::publish() {
        Ordering::Release=>store_release(a.before,a.after,a.start,a.end,a.value,a.time,a.msg),
        Ordering::Relaxed=>store_relaxed(a.before,a.after,a.start,a.end,a.release,a.value,a.time,a.msg),
        _=>false,
    }
}
spec fn winner(c:Rmw<u8>,push:bool)->bool {
    &&& valid(c)
    &&& c.previous==orders::state(push).0 && c.next==orders::busy()
    &&& c.order==orders::win()
}
spec fn serves(a:Publish,c:Rmw<u8>,push:bool)->bool {
    &&& committed(a) && winner(c,push)
    &&& a.after==c.before && a.time==c.op.load_timestamp
}
proof fn acquire(a:Publish,c:Rmw<u8>,push:bool)
    requires serves(a,c,push),
    ensures c.previous==a.value,c.end.contains(a.start),
{
    assert(a.after.hist().get(a.time)==Some((a.value,a.msg)));
    assert(c.before.hist().get(a.time)==Some((c.previous,c.op.load_message_view)));
    ThreadView::contains_strict_contains(c.op.store_message_view,a.msg);
    ThreadView::contains_trans(c.end,c.op.store_message_view,a.msg);
    ThreadView::contains_strict_contains(a.end,a.start);
    ThreadView::contains_trans(c.end,a.end,a.start);
}

proof fn conflict(f:retry::Attempt<u8>,push:bool)
    requires retry::missed(f),f.expected==orders::state(push).0,
        f.order==orders::miss(),
    ensures f.points==f.post,f.actual!=orders::state(push).0,f.end.contains(f.start),
{}

proof fn alternating(put:Publish,take:Rmw<u8>,empty:Publish,reuse:Rmw<u8>,
    initialized:ThreadView,removed:ThreadView)
    requires serves(put,take,false),serves(empty,reuse,true),
        put.start.contains(initialized),
        removed.contains(take.end),empty.start.contains(removed),
        take.after==empty.before,empty.value==orders::state(false).1,
    ensures take.end.contains(initialized),reuse.end.contains(removed),
        reuse.end.contains(initialized),
{
    acquire(put,take,false);
    acquire(empty,reuse,true);
    ThreadView::contains_trans(take.end,put.start,initialized);
    ThreadView::contains_trans(reuse.end,empty.start,removed);
    ThreadView::contains_trans(removed,take.end,initialized);
    ThreadView::contains_trans(reuse.end,removed,initialized);
}
}
