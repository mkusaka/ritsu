use vstd::prelude::*;
include!("../src/io/interval_steps.rs");
macro_rules! verify {
    ($kind:item fn advance_tick($k:ident:MissedTick,$p:ident:u128,$l:ident:u128)->(bool,u128) $body:block) => {
        verus! {
            $kind
            fn advance_tick($k:MissedTick,$p:u128,$l:u128)->(out:(bool,u128))
                requires $p > 0,
                ensures 0 < out.1 <= $p,
                    match $k {
                        MissedTick::Burst => !out.0 && out.1 == $p,
                        MissedTick::Delay => out.0 && out.1 == $p,
                        MissedTick::Skip => out.0 && out.1 as int + $l % $p == $p,
                    },
            $body
        }
    };
}
interval_steps!(verify);
verus! {
fn skip(due:u64,now:u64,period:u64)
    requires due<=now,period>0,
{
    let late=now-due;
    let (anchor,delay)=advance_tick(MissedTick::Skip,period as u128,late as u128);
    assert(anchor && 0 < delay <= u64::MAX);
    let ghost next=now as int + delay;
    assert(next > now && next-period<=now);
    assert(next-due == late as int - late%period + period);
}
}
fn main(){}
