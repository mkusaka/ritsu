#[allow(unused_macros)]
mod recovery {
use vstd::prelude::*;
include!("../../src/runtime/reply/inline_steps.rs");

macro_rules! check_reclaim {
    (fn never_started<W>($w:ident:&Option<Option<W>>)->bool $check:block
     fn reclaim_body<T>($fresh:ident:bool,$body:ident:&mut Option<T>)->Option<T> $take:block) => {
        verus! {
            pub(super) fn never_started<W>($w:&Option<Option<W>>)->(out:bool)
                ensures out==(*$w==Some(None)),
            $check
            pub(super) fn reclaim_body<T>($fresh:bool,$body:&mut Option<T>)->(out:Option<T>)
                ensures if $fresh {out==*old($body) && final($body).is_none()}
                    else {out.is_none() && *final($body)==*old($body)},
            $take
        }
    };
}
reclaim_steps!(check_reclaim);
}
use recovery::{never_started,reclaim_body};
