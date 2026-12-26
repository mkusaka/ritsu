use vstd::prelude::*;
include!("../src/ring_budget_steps.rs");
macro_rules! budget {
    (fn take_slots($f:ident:&mut usize,$n:ident:usize)->bool $take:block
     fn refund_slots($p:ident:&mut usize,$m:ident:usize) $refund:block
     fn release_charge<T>($c:ident:&mut Option<T>,$exit:ident:bool,$u:ident:usize)->Option<T> $release:block) => {
        verus! {
            fn take_slots($f:&mut usize,$n:usize)->(out:bool)
                ensures out==(0<$n<=*old($f)),*final($f)+(if out {$n as int} else {0})==*old($f),
            $take
            fn refund_slots($p:&mut usize,$m:usize)
                requires *old($p)+$m<=usize::MAX,
                ensures *final($p)==*old($p)+$m,
            $refund
            fn release_charge<T>($c:&mut Option<T>,$exit:bool,$u:usize)->(out:Option<T>)
                ensures if $exit && $u==0 {out==*old($c) && final($c).is_none()}
                    else {out.is_none() && *final($c)==*old($c)},
            $release
        }
    }
}
ring_budget_steps!(budget);
verus! {
spec fn held(c:Option<usize>)->int {if c.is_none() {0} else {c.unwrap() as int}}

// Other reservations can change between calls. Their sum is framed.
fn settle(free:&mut usize,c:&mut Option<usize>,exit:bool,n:usize,Ghost(other):Ghost<nat>)
    requires *old(free)+held(*old(c))+other<=usize::MAX,
    ensures *final(free)+held(*final(c))+other==*old(free)+held(*old(c))+other,
        if exit && n==0 {final(c).is_none()} else {*old(c)==*final(c)},
{
    if let Some(m)=release_charge(c,exit,n) {refund_slots(free,m);}
}

fn paired(capacity:usize,a:usize,b:usize,first:bool,pending:usize,exit:bool)->(available:usize)
    requires a>0,b>0,a+b<=capacity,
    ensures available==if pending==0 && exit {capacity as int} else {capacity-a},
{
    let mut free=capacity;
    let first_ok=take_slots(&mut free,a);assert(first_ok);
    let second_ok=take_slots(&mut free,b);assert(second_ok);
    let mut x=Some(a);
    let mut y=Some(b);
    settle(&mut free,&mut x,first,if first {1} else {pending},Ghost(b as nat));
    settle(&mut free,&mut y,true,0,Ghost(a as nat));
    settle(&mut free,&mut x,exit,pending,Ghost(0));
    settle(&mut free,&mut x,exit,pending,Ghost(0));
    settle(&mut free,&mut y,true,0,Ghost(held(x) as nat));
    free
}
}
fn main() {}
