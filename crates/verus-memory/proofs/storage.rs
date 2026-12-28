use vstd::prelude::*;
include!("../src/storage_steps.rs");
include!("support/count_steps.rs");

verus! {
// Every offset addresses a different cell including across wrap.
fn separate(a:usize,b:usize,h:usize,c:usize)
    requires h < c, a < b, b < c,
{
    let x = physical(h,a,c);
    let y = physical(h,b,c);
    assert(x != y);
}

// A protected value cannot be reclaimed by a nonfinal release. The
// final release prevents resurrection, including for a reused index.
fn final_release<T>(count:usize, generation:u64, slot:&mut Option<T>) -> (out:Option<T>)
    requires count > 0, old(slot).is_some(),
    ensures count == 1 ==> out == *old(slot) && final(slot).is_none(),
        count > 1 ==> out.is_none() && *final(slot) == *old(slot),
{
    let n = decrement(count).unwrap();
    if let Some(id) = release_right(count,generation) {
        assert(n == 0 && id == generation);
        let invalid = increment(n);
        assert(invalid.is_none());
        let value = remove(slot);
        if let Some(next) = advance(generation) {
            let stale = matches_generation(generation,next);
            assert(!stale);
        }
        value
    } else { None }
}

// A retirement races the final observer group. Exactly one release
// transfers the original value, either before or after retirement.
fn retire_with_observer<T>(value:T, generation:u64, observer_first:bool) -> (out:(Option<T>,Option<T>))
    ensures
        observer_first ==> out == (None::<T>, Some(value)),
        !observer_first ==> out == (Some(value), None::<T>),
{
    let mut slot = Some(value);
    let active = increment(1).unwrap();
    let first = final_release(active,generation,&mut slot);
    let remaining = decrement(active).unwrap();
    let last = final_release(remaining,generation,&mut slot);
    assert(slot.is_none());
    if observer_first { (first,last) } else { (last,first) }
}
}
fn main() {}
