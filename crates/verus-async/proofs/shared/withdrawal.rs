// A consumer disarms exactly one local ticket or observer. The
// enclosing lock or exclusive borrow identifies the current owner.
use vstd::prelude::*;
include!("../../src/waiter.rs");
macro_rules! checked_withdrawal {
    ($register:item pub fn claim<W>($slot:ident:&mut Option<W>)->Option<W> $body:block) => {
        verus! {
            pub(super) fn claim<W>($slot:&mut Option<W>)->(out:Option<W>)
                ensures out==*old($slot),final($slot).is_none(),
            $body
        }
    }
}
waiter_transitions!(checked_withdrawal);
