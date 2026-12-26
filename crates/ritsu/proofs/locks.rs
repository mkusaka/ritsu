use vstd::prelude::*;
include!("../src/sync/lock_steps.rs");

macro_rules! checked {
    (fn withdraw<T>($s:ident: &mut Option<T>) -> Option<T> $take:block
     fn restore<T>($a:ident: &mut Option<T>, $v:ident: T) $put:block
     fn exclusive($r:ident: usize) -> bool $test:block) => {
        verus! {
            fn withdraw<T>($s: &mut Option<T>) -> (out: Option<T>)
                ensures *final($s) == None::<T>, out == *old($s),
            $take
            fn restore<T>($a: &mut Option<T>, $v: T)
                requires *old($a) == None::<T>,
                ensures *final($a) == Some($v),
            $put
            fn exclusive($r: usize) -> (out: bool)
                ensures out <==> $r == 1,
            $test
        }
    }
}
lock_steps!(checked);
verus! {
// Count is sampled after acquiring the turnstile. There are no externally
// cloneable Arc handles. Each live reader owns one extra reference.
fn guarded_transfer<T>(data: T, count: usize, Ghost(readers): Ghost<nat>) -> (out: Option<T>)
    requires count == readers + 1,
    ensures out == Some(data),
{
    let mut cell = Some(data);
    if exclusive(count) {
        assert(readers == 0);
        let guard = withdraw(&mut cell).unwrap();
        let other = withdraw(&mut cell);
        assert(other.is_none());
        restore(&mut cell, guard);
    } else {
        assert(readers > 0);
    }
    cell
}
}
fn main() {}
