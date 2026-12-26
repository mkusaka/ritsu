use vstd::prelude::*;
include!("../src/compact_steps.rs");

macro_rules! checked {
    (fn next_generation($n:ident: u64) -> Option<u64> $next:block
     fn can_abort($h:ident: u64, $a:ident: Option<u64>) -> bool $test:block) => {
        verus! {
            fn next_generation($n: u64) -> (out: Option<u64>)
                ensures
                    out.is_none() <==> $n == u64::MAX,
                    out.is_some() ==> out.unwrap() as int == $n as int + 1,
            $next

            fn can_abort($h: u64, $a: Option<u64>) -> (out: bool)
                ensures out <==> $a == Some($h),
            $test
        }
    }
}
compact_steps!(checked);

verus! {
fn reuse(previous: u64, high_water: u64)
    requires previous <= high_water,
{
    if let Some(fresh) = next_generation(high_water) {
        let stale = can_abort(previous, Some(fresh));
        let valid = can_abort(fresh, Some(fresh));
        let repeated = can_abort(fresh, None);
        assert(!stale && valid && !repeated);
    } else {
        assert(high_water == u64::MAX);
    }
}
}
fn main() {}

include!("../src/compact_result.rs");
macro_rules! result_check {
    (fn publish<T>($s:ident: &mut Option<T>, $v:ident: T) $write:block
     fn extract<T>($a:ident: &mut Option<T>, $b:ident: &mut Option<T>) $read:block) => {
        verus! {
            fn publish<T>($s: &mut Option<T>, $v: T)
                requires old($s).is_none(),
                ensures *final($s) == Some($v),
            $write
            fn extract<T>($a: &mut Option<T>, $b: &mut Option<T>)
                requires old($b).is_none(),
                ensures final($a).is_none(), *final($b) == *old($a),
            $read
        }
    }
}
compact_result!(result_check);

verus! {
fn join_once<T>(value: T) -> (out: Option<T>)
    ensures out == Some(value),
{
    let mut slot = None;
    let mut first = None;
    let mut again = None;
    publish(&mut slot, value);
    extract(&mut slot, &mut first);
    extract(&mut slot, &mut again);
    assert(again.is_none());
    first
}
}
