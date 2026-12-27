use vstd::prelude::*;
include!("../src/ring_budget_steps.rs");
macro_rules! budget {
    (fn take_slots($f:ident:&mut usize,$n:ident:usize)->bool $take:block
     fn refund_slots($p:ident:&mut usize,$m:ident:usize) $refund:block
     fn release_charge<T>($c:ident:&mut Option<T>,$exit:ident:bool,$u:ident:usize)->Option<T> $release:block
     fn settle_charge<T,R,F:FnOnce(T)->R>($a:ident:&mut Option<T>,$x:ident:bool,
        $d:ident:Option<usize>,$r:ident:F)->Option<R> $settle:block) => {
        verus! {
            pub fn take_slots($f:&mut usize,$n:usize)->(out:bool)
                ensures out==(0<$n<=*old($f)),*final($f)+(if out {$n as int} else {0})==*old($f),
            $take
            pub fn refund_slots($p:&mut usize,$m:usize)
                requires *old($p)+$m<=usize::MAX,
                ensures *final($p)==*old($p)+$m,
            $refund
            fn release_charge<T>($c:&mut Option<T>,$exit:bool,$u:usize)->(out:Option<T>)
                ensures if $exit && $u==0 {out==*old($c) && final($c).is_none()}
                    else {out.is_none() && *final($c)==*old($c)},
            $release
            fn settle_charge<T,R,F:FnOnce(T)->R>($a:&mut Option<T>,$x:bool,
                $d:Option<usize>,$r:F)->(out:Option<R>)
                requires $x && ($d.is_none() || $d==Some(0)) && old($a).is_some()
                    ==> $r.requires((old($a).unwrap(),)),
                ensures if $x && ($d.is_none() || $d==Some(0)) && old($a).is_some() {
                    final($a).is_none() && out.is_some() && $r.ensures((old($a).unwrap(),),out.unwrap())
                } else {out.is_none() && *final($a)==*old($a)},
            $settle
        }
    }
}
ring_budget_steps!(budget);
verus! {
pub open spec fn held(c:Option<usize>)->int {if c.is_none() {0} else {c.unwrap() as int}}

// Other reservations can change between calls. Their sum is framed.
pub fn settle(free:&mut usize,c:&mut Option<usize>,exit:bool,n:usize,Ghost(other):Ghost<nat>)
    requires *old(free)+held(*old(c))+other<=usize::MAX,
    ensures *final(free)+held(*final(c))+other==*old(free)+held(*old(c))+other,
        if exit && n==0 {final(c).is_none()} else {*old(c)==*final(c)},
{
    let prior=*free;
    let updated=settle_charge(c,exit,Some(n),move |m:usize|->(after:usize)
        requires prior+m<=usize::MAX,
        ensures after==prior+m,
    {
        let mut available=prior;
        refund_slots(&mut available,m);
        available
    });
    if let Some(amount)=updated {*free=amount;}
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

// Two possible replacement reservations share one reclaimed charge.
// Each attempt may happen before or after the second terminal fact.
// A failed setup returns only the slots actually reserved by that caller.
fn compete(depth:usize,other:usize,exit_first:bool,cut:u8,
    a:usize,b:usize,rollback:bool)->(out:(usize,bool,bool))
    requires 0<depth<=256,depth+other<=usize::MAX,cut<=2,
        0<a<=256,0<b<=256,
    ensures out.1==(cut==0 && a<=depth),
        out.2==(cut<=1 && b+(if out.1 && !rollback {a as int} else {0})<=depth),
        out.0+(if out.1 && !rollback {a as int} else {0})+(if out.2 {b as int} else {0})==depth,
        a+b>depth && !rollback ==> !(out.1 && out.2),
{
    let mut free=0usize;
    let mut old_ring=Some(depth);
    settle(&mut free,&mut old_ring,exit_first,if exit_first {1} else {0},Ghost(other as nat));
    assert(free==0 && old_ring==Some(depth));
    if cut==0 {
        settle(&mut free,&mut old_ring,true,0,Ghost(other as nat));
    }
    let first=take_slots(&mut free,a);
    if first && rollback { refund_slots(&mut free,a); }
    let ghost committed=if first && !rollback {a as nat} else {0nat};
    if cut==1 {
        settle(&mut free,&mut old_ring,true,0,Ghost(other as nat+committed));
    }
    let second=take_slots(&mut free,b);
    let ghost used=committed+(if second {b as nat} else {0nat});
    settle(&mut free,&mut old_ring,true,0,Ghost(other as nat+used));
    assert(old_ring.is_none());
    let before=free;
    if cfg!(replay_refund_control) && other as u128 + (depth as u128)*2 <= usize::MAX as u128 { old_ring=Some(depth); }
    settle(&mut free,&mut old_ring,true,0,Ghost(other as nat+used));
    assert(free==before);
    (free,first,second)
}
}
fn main() {}
