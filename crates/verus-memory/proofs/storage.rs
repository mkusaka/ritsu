use vstd::prelude::*;
include!("../src/storage_steps.rs");
include!("../src/count_steps.rs");
macro_rules! checked {
    (pub(super) fn physical($h:ident: usize,$i:ident: usize,$c:ident: usize) -> usize $index:block
     pub(super) fn place<T>($slot:ident: &mut Option<T>, $value:ident: T) $write:block
     pub(super) fn remove<T>($cell:ident: &mut Option<T>) -> Option<T> $read:block
     pub(super) fn advance($g:ident: u64) -> Option<u64> $next:block
     pub(super) fn matches_generation($a:ident: u64, $b:ident: u64) -> bool $eq:block) => {
        verus! {
            fn physical($h:usize,$i:usize,$c:usize) -> (out:usize)
                requires $h < $c, $i <= $c,
                ensures out < $c, out as int == if $h + $i < $c {
                    $h as int + $i
                } else { $h as int + $i - $c },
            $index
            fn place<T>($slot:&mut Option<T>, $value:T)
                requires old($slot).is_none(),
                ensures *final($slot) == Some($value),
            $write
            fn remove<T>($cell:&mut Option<T>) -> (out:Option<T>)
                ensures out == *old($cell), final($cell).is_none(),
            $read
            fn advance($g:u64) -> (out:Option<u64>)
                ensures out.is_some() <==> $g < u64::MAX,
                    out.is_some() ==> out.unwrap() == $g + 1,
            $next
            fn matches_generation($a:u64, $b:u64) -> (out:bool)
                ensures out <==> $a == $b,
            $eq
        }
    };
    (fn increment($n:ident:usize) -> Option<usize> $plus:block
     fn decrement($m:ident:usize) -> Option<usize> $minus:block
     fn release_right<T>($prev:ident:usize,$key:ident:T) -> Option<T> $last:block) => {
        verus! {
            fn increment($n:usize) -> (out:Option<usize>)
                ensures out.is_some() <==> 0 < $n < usize::MAX,
                    out.is_some() ==> out.unwrap() == $n + 1,
            $plus
            fn decrement($m:usize) -> (out:Option<usize>)
                ensures out.is_some() <==> $m > 0,
                    out.is_some() ==> out.unwrap() + 1 == $m,
            $minus
            fn release_right<T>($prev:usize,$key:T) -> (out:Option<T>)
                ensures out == if $prev == 1 { Some($key) } else { None },
            $last
        }
    };
}
storage_steps!(checked);
count_steps!(checked);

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
