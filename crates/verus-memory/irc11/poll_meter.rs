// One diagnostic counter. Other counters have independent histories.
// The operation cannot authorize a poll or publish a result.
include!("queue.rs");
include!("../proofs/support/history_dense.rs");
include!("../../ritsu/src/diagnostic_steps.rs");
use vstd::thread_view::{ViewSeen, ReleaseViewSeen};
macro_rules! checked_event {
    (#[inline] pub(crate) fn count_poll_event($cell:ident:&AtomicUsize) {
        $target:ident.fetch_add($unit:expr, $order:ident);
    }) => {
        verus! {
            fn count_poll_event($cell:&PAtomicWeakUsize,
                Tracked(pt):Tracked<&mut AtomicPointsTo<usize>>,
                Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
                Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(value):Ghost<usize>)
                requires $cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),
                ensures final(pt).loc()==$cell.loc(),
                    frontier(*final(pt),base,last+1,if value==usize::MAX {0usize}else{(value+1) as usize}),
            {
                let ghost before=*pt;
                let ghost start=vs@;
                let amount=if cfg!(missing_poll_control) {0usize} else {$unit};
                let (old,acq,op)=$target.fetch_add_wrapping(amount,Ordering::$order,
                    Tracked(vs),Tracked(rel),Tracked(pt));
                proof {
                    let next=vstd::wrapping::usize_specs::wrapping_add(old,amount);
                    let c=Rmw{before,after:*pt,previous:old,next,start,end:vs@,
                        release:rel@,acquire:acq@@,op:op@,order:Ordering::$order};
                    extend(c,base,last,value);
                }
            }
        }
    };
}
poll_event_steps!(checked_event);
