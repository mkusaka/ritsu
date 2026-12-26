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
