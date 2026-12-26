include!("../../src/weak_steps.rs");

macro_rules! weak_checked {
    (fn detach_last<T>($s:ident:&mut Option<T>,$n:ident:usize)->Option<T> $body:block) => {
        verus! {
            fn detach_last<T>($s:&mut Option<T>,$n:usize)->(out:Option<T>)
                ensures if $n==1 {out==*old($s) && final($s).is_none()}
                    else {out.is_none() && *final($s)==*old($s)},
            $body
        }
    };
}
weak_steps!(weak_checked);

include!("../../src/anchor_steps.rs");
macro_rules! check_anchor {
    (fn shared_release($n:ident:usize)->Option<usize> $body:block) => {
        verus! {
            fn shared_release($n:usize)->(out:Option<usize>)
                ensures out.is_some()==($n>2),
                    out.is_some() ==> out.unwrap()+1==$n && out.unwrap()>=2,
            $body
        }
    };
}
anchor_steps!(check_anchor);
