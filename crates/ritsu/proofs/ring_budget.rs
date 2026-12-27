use vstd::prelude::*;
#[path = "../src/ring_budget_steps.rs"]
mod ring_budget_steps;
pub(crate) use ring_budget_steps::{refund_slots, settle_charge, take_slots};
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
