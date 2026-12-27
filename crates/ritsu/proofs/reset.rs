include!("listener.rs");
#[path = "../src/primitives/reset_steps.rs"]
mod reset_steps;
use reset_steps::*;
#[path = "../src/permit_steps.rs"]
mod permit_steps;
use permit_steps::release_credit;

verus! {
// Exhausting the allocatable ticket range cannot prevent an immediate
// wait on an already-open gate. No map entry may use the sentinel.
fn raised_at_limit<W>() -> (ticket:u128)
    ensures ticket==u128::MAX,
{
    let mut q=BTreeMap::<u128,Option<W>>::new();
    let mut next=u128::MAX;
    assert(fresh(q@,next));
    let id=enter(&mut q,&mut next,true);
    assert(next==u128::MAX && q@.is_empty());
    let active=listening(id);
    assert(!active);
    id
}

fn pulse<W>(old:W, new:W) -> (out:(W,W))
    ensures out==(old,new),
{
    let mut q=BTreeMap::<u128,Option<W>>::new();
    let mut raised=false;
    let mut next=0u128;
    assert(fresh(q@,next));
    let mut id=enter(&mut q,&mut next,raised);
    let bound=poll_listener(&mut q,&mut id,Some(old));
    assert(bound==Ok::<_,Option<W>>(None));
    let mut batch=raise(&mut q,&mut raised).unwrap();
    let repeated=raise(&mut q,&mut raised);
    assert(repeated.is_none());
    assert(fresh(q@,next));
    let immediate=enter(&mut q,&mut next,raised);
    let live=listening(immediate);
    assert(!live);
    let changed=reset_flag(&mut raised);
    assert(changed);
    let later=enter(&mut q,&mut next,raised);
    let unused=match poll_listener(&mut q,&mut id,Some(new)) {
        Err(value)=>value.unwrap(), Ok(value) => {assert(false); value.unwrap()}
    };
    assert(q@.contains_key(later));
    let prior=withdraw(&mut batch,0u128).unwrap().unwrap();
    (prior,unused)
}

fn auto(free:usize, waiting:bool) -> (out:(usize,bool))
    requires free<=1, waiting ==> free==0,
    ensures out.1==waiting, out.0==(if waiting {0usize} else {1usize}),
{
    if merge_signal(true,free) { return (free,false); }
    release_credit(free,waiting)
}
}
