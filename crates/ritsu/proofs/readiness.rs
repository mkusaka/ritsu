// Initialized allocation transfer.
use vstd::prelude::*;
include!("../src/io/buffer_pool_steps.rs");

macro_rules! check {
    (fn checkout<T>($a:ident:&mut Vec<T>)->Option<T> $pop:block
     fn recycle<T>($b:ident:&mut Vec<T>,$v:ident:T) $push:block) => {
        verus! {
            fn checkout<T>($a:&mut Vec<T>)->(out:Option<T>)
                requires old($a)@.len() > 0,
                ensures out == Some(old($a)@.last()),final($a)@ == old($a)@.drop_last(),
            $pop
            fn recycle<T>($b:&mut Vec<T>,$v:T)
                requires old($b)@.len() < usize::MAX,
                ensures final($b)@ == old($b)@.push($v),
            $push
        }
    };
}
pool_steps!(check);

verus! {
fn round_trip<T>(pool:&mut Vec<T>)
    requires old(pool)@.len()>0, old(pool)@.len() <= usize::MAX,
    ensures final(pool)@ == old(pool)@,
{
    let buffer=checkout(pool).unwrap();
    recycle(pool,buffer);
    assert(pool@ =~= old(pool)@);
}
}
fn main(){}
