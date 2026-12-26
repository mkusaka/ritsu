use vstd::prelude::*;
include!("../src/primitives/version_steps.rs");

macro_rules! checked {
    (fn advance($r:ident: u64, $c:ident: bool) -> (u64, bool, bool) $publish:block
     fn observe($n:ident: u64, $closed:ident: bool, $s:ident: &mut u64) -> Option<Option<u64>> $read:block) => {
        verus! {
            fn advance($r:u64, $c:bool) -> (out:(u64,bool,bool))
                ensures
                    out.2 == (!$c && $r < u64::MAX),
                    out.2 ==> out.0 == $r + 1,
                    !out.2 ==> out.0 == $r,
                    out.1 == ($c || out.0 == u64::MAX),
            $publish

            fn observe($n:u64, $closed:bool, $s:&mut u64) -> (out:Option<Option<u64>>)
                requires *old($s) <= $n,
                ensures
                    *final($s) == $n,
                    *old($s) < $n ==> out == Some(Some($n)),
                    *old($s) == $n ==> out == (if $closed { Some(None) } else { None }),
                    out.is_none() ==> *old($s) == *final($s),
            $read
        }
    }
}
version_steps!(checked);

verus! {
// A pending check may be abandoned. After one or two notifications,
// closing drains the latest revision once, even at exhaustion.
fn coalesce_then_close(start:u64) -> (out:u64)
    requires start < u64::MAX,
    ensures out > start, out <= start + 2,
{
    let mut seen = start;
    let pending = observe(start, false, &mut seen);
    assert(pending.is_none() && seen == start);
    let (first, sealed, accepted) = advance(start, false);
    assert(accepted);
    let (latest, _, _) = advance(first, sealed);
    let (same, closed, late) = advance(latest, true);
    assert(!late && same == latest && closed);
    let result = observe(same, closed, &mut seen).unwrap().unwrap();
    let end = observe(same, closed, &mut seen).unwrap();
    assert(end.is_none());
    result
}
}
fn main() {}
