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
