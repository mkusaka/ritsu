include!("retirement_wait.rs");
include!("../src/exit_steps.rs");
macro_rules! checked_exit {
    (fn exit_signal<R,T>($s:ident:&mut Option<R>,$w:ident:&mut Option<T>,$r:ident:R)->Option<T> $body:block) => {
        verus! {
            fn exit_signal<R,T>($s:&mut Option<R>,$w:&mut Option<T>,$r:R)->(out:Option<T>)
                ensures
                    old($s).is_some() ==> out.is_none() && *final($s)==*old($s) && *final($w)==*old($w),
                    old($s).is_none() ==> *final($s)==Some($r) && out==*old($w) && final($w).is_none(),
            $body
        }
    }
}
exit_steps!(checked_exit);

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

macro_rules! checked_wait {
    (fn self_wait($w:ident:bool,$r:ident:bool,$n:ident:usize)->bool $body:block) => {
        verus! {
            fn self_wait($w:bool,$r:bool,$n:usize)->(blocked:bool)
                ensures $w ==> blocked,
                    $r && $n>0 ==> blocked,
                    !$w && (!$r || $n==0) ==> !blocked,
            $body
        }
    }
}
self_wait_steps!(checked_wait);
