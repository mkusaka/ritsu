include!("retirement_wait.rs");
#[path = "../src/exit_steps.rs"]
mod exit_steps;
use exit_steps::{exit_signal, self_wait};

verus! {
// Move the existing event set to the notifier. Only the first publisher
// can acquire a target ticket. An observer arriving later sees the result.
fn enrolled_exit<W,R>(head:Head<Option<W>>,queue:Tail<Option<W>>,mut next:u128,r:R,second:R)
    ->(out:(R,Head<Option<W>>,Tail<Option<W>>,u128))
    requires btree_map_wf(&queue),fifo(head,queue@),
        fresh(members(head,queue@),next),next<u128::MAX,
    ensures out.0==r,out.3==next,
        members(out.1,out.2@)==members(head,queue@).insert(next,None),
{
    let mut h=head;
    let mut q=queue;
    let key=enroll_monitor(&mut h,&mut q,&mut next);
    let mut waiters=Some((h,q));
    let mut result=None;
    let (head,tail)=exit_signal(&mut result,&mut waiters,r).unwrap();
    if cfg!(forget_exit_control) {result=None;}
    let duplicate=exit_signal(&mut result,&mut waiters,second);
    assert(duplicate.is_none());
    (result.unwrap(),head,tail,key)
}
}
