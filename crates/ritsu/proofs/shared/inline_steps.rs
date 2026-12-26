include!("../../src/runtime/reply/inline_steps.rs");
macro_rules! checked_inline {
    (fn settle_inline<C,R>($c:ident:&mut Option<C>, $o:ident:Option<R>) -> Option<(C,R)> $b:block) => {
        verus! {
            fn settle_inline<C,R>($c:&mut Option<C>, $o:Option<R>) -> (out:Option<(C,R)>)
                requires old($c).is_some(),
                ensures match $o {
                    Some(value) => out == Some((old($c).unwrap(),value)) && final($c).is_none(),
                    None => out.is_none() && *final($c) == *old($c),
                },
            $b
        }
    }
}
inline_steps!(checked_inline);
include!("../../src/runtime/cleanup_steps.rs");
macro_rules! checked_cleanup {
    (fn after_cleanup<T>($r:ident:T, $f:ident:T, $c:ident:bool) -> (T,Option<T>) $b:block) => {
        verus! {
            fn after_cleanup<T>($r:T, $f:T, $c:bool) -> (out:(T,Option<T>))
                ensures out == (if $c { ($r,None) } else { ($f,Some($r)) }),
            $b
        }
    }
}
cleanup_steps!(checked_cleanup);

use std::task::Poll;
include!("../../src/runtime/reply/poll_steps.rs");
macro_rules! checked_poll {
    (fn settle_poll<C,T,E>($c:ident:&mut Option<C>,$p:ident:Option<Result<Poll<T>,()>>,$e:ident:E)
        ->Option<(C,Result<T,E>)> $body:block) => {
        verus! {
            fn settle_poll<C,T,E>($c:&mut Option<C>,$p:Option<Result<Poll<T>,()>>,$e:E)
                    ->(out:Option<(C,Result<T,E>)>)
                requires old($c).is_some(),
                ensures match $p {
                    Some(Ok(Poll::Pending))=>out.is_none() && *final($c)==*old($c),
                    Some(Ok(Poll::Ready(v)))=>out==Some((old($c).unwrap(),Ok(v))) && final($c).is_none(),
                    _=>out==Some((old($c).unwrap(),Err($e))) && final($c).is_none(),
                },
            $body
        }
    }
}
poll_steps!(checked_poll);
verus! {
fn terminal_inline<C,T>(credit:&mut Option<C>,value:Option<T>,run:bool)->(out:(C,Option<T>))
    requires old(credit).is_some(),!run ==> value.is_none(),
    ensures final(credit).is_none(),out==(old(credit).unwrap(),value),
{
    let observed=if run {
        match value {
            Some(v)=>Some(Ok(Poll::Ready(v))),
            None=>Some(Err(())),
        }
    } else {None};
    let (lease,result)=settle_poll(credit,observed,()).unwrap();
    (lease,result.ok())
}
}
