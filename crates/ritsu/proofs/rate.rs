use vstd::prelude::*;
include!("../src/time/rate_steps.rs");

macro_rules! checked_rate {
    (fn uncontended($wait:ident:usize)->bool $first:block
     fn refill($t:ident:u32,$cap:ident:u32,$p:ident:u128)->(u32,bool) $refill:block
     fn charge($b:ident:u32,$n:ident:u32)->Result<u32,u32> $charge:block
     fn matured<T>($due:ident:Option<T>,$ready:ident:bool)->Result<T,Option<T>> $mature:block) => {
        verus! {
            fn uncontended($wait:usize)->(out:bool)
                ensures out==($wait==0),
            $first
            fn refill($t:u32,$cap:u32,$p:u128)->(out:(u32,bool))
                requires $t<=$cap,
                ensures $t<=out.0<=$cap,
                    out.1==($t+$p>=$cap),
                    out.1 ==> out.0==$cap,
                    !out.1 ==> out.0==$t+$p && $p<u32::MAX,
            $refill
            fn charge($b:u32,$n:u32)->(out:Result<u32,u32>)
                ensures match out {
                    Ok(left) => left+$n==$b,
                    Err(need) => 0<need && $b+need==$n,
                },
            $charge
            fn matured<T>($due:Option<T>,$ready:bool)->(out:Result<T,Option<T>>)
                ensures match out {
                    Ok(end) => $due==Some(end) && $ready,
                    Err(wait) => $due==wait && (!$ready || $due.is_none()),
                },
            $mature
        }
    };
}
rate_steps!(checked_rate);

verus! {

// One take while holding the bucket mutex. None is an unrepresentable
// deadline, including when the physical clock has already reached MAX.
fn take<T>(tokens:u32,capacity:u32,periods:u128,n:u32,deadline:Option<T>,reached:bool)
    ->(out:(u32,Result<(),Option<T>>))
    requires tokens<=capacity,n<=capacity,
    ensures
        out.0<=capacity,
        tokens+periods>=capacity ==> out.0+n==capacity && out.1==Ok(()),
        tokens+periods<capacity && n<=tokens+periods ==>
            out.0+n==tokens+periods && out.1==Ok(()),
        tokens+periods<n ==> if reached && deadline.is_some() {
            out.0==0 && out.1==Ok(())
        } else {
            out.0==tokens+periods && out.1==Err(deadline)
        },
{
    let (balance,_) = refill(tokens,capacity,periods);
    match charge(balance,n) {
        Ok(left) => (left,Ok(())),
        Err(_) => match matured(deadline,reached) {
            Ok(_) => (0,Ok(())),
            Err(wait) => (balance,Err(wait)),
        },
    }
}

// A queued follower may not use the arrival fast path. Returning None
// distinguishes this case from an attempted but unfunded request.
fn try_now<T>(waiting:usize,tokens:u32,capacity:u32,periods:u128,n:u32,
              deadline:Option<T>,reached:bool)
    ->(out:(u32,Option<Result<(),Option<T>>>))
    requires tokens<=capacity,n<=capacity,
    ensures
        out.1.is_none()==(waiting>0),
        waiting>0 ==> out.0==tokens,
        waiting==0 && n<=tokens+periods ==> out.1==Some(Ok(())),
        waiting==0 && tokens+periods<n && deadline.is_none() ==>
            out.1==Some(Err(None)) && out.0==tokens+periods,
{
    if !uncontended(waiting) {
        return (tokens,None);
    }
    let (balance,status) = take(tokens,capacity,periods,n,deadline,reached);
    (balance,Some(status))
}
}
fn main() {}
