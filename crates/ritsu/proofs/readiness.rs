//! Readiness authority and initialized allocation transfer.
use vstd::prelude::*;
include!("../src/io/readiness_steps.rs");
include!("../src/io/buffer_pool_steps.rs");

macro_rules! check {
    (fn next_token($n:ident:u64)->Option<u64> $next:block
     fn wait_if_registered<T>($l:ident:&mut Option<T>)->Option<T> $take:block
     fn directions($r:ident:bool,$w:ident:bool,$e:ident:bool)->(bool,bool) $dirs:block) => {
        verus! {
            fn next_token($n:u64)->(out:Option<u64>)
                ensures out.is_none() <==> $n == u64::MAX,
                    out.is_some() ==> out.unwrap() as int == $n as int + 1,
            $next
            fn wait_if_registered<T>($l:&mut Option<T>)->(out:Option<T>)
                ensures out == *old($l), final($l).is_none(),
            $take
            fn directions($r:bool,$w:bool,$e:bool)->(out:(bool,bool))
                ensures out.0 <==> $r || $e, out.1 <==> $w || $e,
            $dirs
        }
    };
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
readiness_steps!(check);
pool_steps!(check);

verus! {
fn reuse(stale:u64, previous:u64, listener:u64)
    requires stale <= previous,
{
    if let Some(token) = next_token(previous) {
        assert(stale < token);
        let mut registration = None::<u64>;
        let first = wait_if_registered(&mut registration);
        assert(first.is_none());
        registration=Some(listener);
        let retry=wait_if_registered(&mut registration);
        assert(retry == Some(listener));
        let again=wait_if_registered(&mut registration);
        assert(again.is_none());
    }
}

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
