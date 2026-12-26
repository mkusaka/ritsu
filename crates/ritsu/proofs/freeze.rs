use vstd::prelude::*;
use vstd::simple_pptr::{PPtr,PointsTo};
include!("../src/freeze_steps.rs");

// Interpret the sole receiver drop as consuming its linear permission.
// The ring payload remains live even if recovery never makes progress.
// Closing the real channel and waking all queued observers are external.
macro_rules! checked {
    (fn freeze<Q,F>($q:ident:Q,$f:ident:F)->F {
        drop($released:ident);
        $retained:ident
    }) => {
        verus! {
            fn freeze<T>($q:PPtr<T>,$f:PPtr<T>,Tracked(q_right):Tracked<PointsTo<T>>,
                Tracked(f_right):Tracked<PointsTo<T>>)->(out:(T,PPtr<T>,Tracked<PointsTo<T>>))
                requires q_right.pptr()==$q, f_right.pptr()==$f, $q!=$f,
                    q_right.is_init(),f_right.is_init(),
                ensures out.0==q_right.value(),out.1==$f,out.2@==f_right,
            {
                let rejected=$released.into_inner(Tracked(q_right));
                (rejected,$retained,Tracked(f_right))
            }
        }
    };
}
freeze_steps!(checked);
fn main(){}
