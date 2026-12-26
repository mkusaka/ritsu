// A granted but unobserved permit counts as a reservation.
use vstd::prelude::*;
include!("../src/permit_steps.rs");

macro_rules! checked {
    (fn release_credit($free:ident: usize, $waiting:ident: bool) -> (usize, bool) $body:block) => {
        verus! {
            fn release_credit($free: usize, $waiting: bool) -> (out: (usize, bool))
                requires $free < usize::MAX,
                ensures out.1 == $waiting,
                    out.0 as int + (if out.1 { 1int } else { 0int }) == $free as int + 1,
            $body
        }
    }
}
permit_steps!(checked);

verus! {
    // Both cancellation of an unobserved grant and normal guard destruction
    // return exactly one occupied credit.
    fn give_back(cap: usize, free: usize, reserved: usize, owned: usize,
                 cancelled: bool, waiting: bool) -> (out: (usize, usize, usize))
        requires
            free as int + reserved as int + owned as int == cap as int,
            if cancelled { reserved > 0 } else { owned > 0 },
            waiting ==> free == 0,
        ensures
            out.0 as int + out.1 as int + out.2 as int == cap as int,
            waiting ==> out.0 == 0,
            !waiting ==> out.0 as int == free as int + 1,
            out.2 as int == owned as int - (if cancelled { 0int } else { 1int }),
    {
        let (available, transfer) = release_credit(free, waiting);
        let pending = if cancelled { reserved - 1 } else { reserved };
        (available, if transfer { pending + 1 } else { pending },
         if cancelled { owned } else { owned - 1 })
    }

    fn observe(cap: usize, free: usize, reserved: usize, owned: usize, queued: bool)
        -> (out: (usize, usize, usize))
        requires
            free as int + reserved as int + owned as int == cap as int,
            if queued { reserved > 0 } else { free > 0 },
        ensures
            out.0 as int + out.1 as int + out.2 as int == cap as int,
            out.2 as int == owned as int + 1,
    {
        if queued { (free, reserved - 1, owned + 1) }
        else { (free - 1, reserved, owned + 1) }
    }
}
fn main() {}
