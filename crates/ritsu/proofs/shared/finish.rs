macro_rules! check_finish {
    (#[inline] fn finish_one<T,R>($x:ident:T,$u:ident:bool,
        $guard:ident:impl FnOnce(T)->R,$run:ident:impl FnOnce(T)->R)->R $body:block) => {
        verus! {
            fn finish_one<T,R,A:Fn(T)->R,B:Fn(T)->R>($x:T,$u:bool,$guard:A,$run:B)->(out:R)
                requires if $u {$guard.requires(($x,))} else {$run.requires(($x,))},
                ensures if $u {$guard.ensures(($x,),out)} else {$run.ensures(($x,),out)},
            $body
        }
    }
}
