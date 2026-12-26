use vstd::prelude::*;
include!("../src/fs_steps.rs");
include!("../src/io/timer_steps.rs");

macro_rules! checked {
    (fn limit($l:ident:usize)->usize $lim:block
     fn check_count($a:ident:usize,$n:ident:usize)->Option<usize> $check:block) => {
        verus! {
            fn limit($l:usize)->(out:usize)
                ensures out <= $l, out <= 65536, $l<=65536 ==> out==$l, $l>65536 ==> out==65536,
            $lim
            fn check_count($a:usize,$n:usize)->(out:Option<usize>)
                ensures out.is_some() <==> $n<=$a, out.is_some() ==> out.unwrap()==$n,
            $check
        }
    };
    (fn new_stamp($n:ident:u64)->Option<u64> $new:block
     fn unregister<T>($s:ident:&mut Option<T>)->Option<T> $remove:block) => {
        verus! {
            fn new_stamp($n:u64)->(out:Option<u64>)
                ensures out.is_none() <==> $n==u64::MAX, out.is_some() ==> out.unwrap() as int==$n as int+1,
            $new
            fn unregister<T>($s:&mut Option<T>)->(out:Option<T>)
                ensures final($s).is_none(), out==*old($s),
            $remove
        }
    }
}
cursor_steps!(checked);
timer_steps!(checked);

verus! {
fn stage(capacity:usize, reported:usize) -> (out:Option<usize>)
    ensures
        out.is_some() ==> out.unwrap() <= capacity && out.unwrap()<=65536,
        reported <= capacity && reported <= 65536 ==> out==Some(reported),
{
    check_count(limit(capacity),reported)
}

fn reset(key:&mut Option<u64>, high:u64)
    requires old(key).is_some(),old(key).unwrap()<=high,
    ensures final(key).is_some() ==> final(key).unwrap()>old(key).unwrap(),
{
    let previous = unregister(key);
    let duplicate = unregister(key);
    assert(duplicate.is_none());
    if let Some(next) = new_stamp(high) {
        *key=Some(next);
        assert(previous.unwrap()<next);
    }
}
}
fn main(){}
