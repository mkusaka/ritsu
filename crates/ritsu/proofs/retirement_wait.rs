include!("listener.rs");
include!("../src/report_steps.rs");
macro_rules! checked_report {
    (fn pending_report<T>($n:ident:usize,$t:ident:T)->Option<T> $body:block) => {
        verus! {
            fn pending_report<T>($n:usize,$t:T)->(out:Option<T>)
                ensures out==if $n==0 {None} else {Some($t)},
            $body
        }
    };
}
report_steps!(checked_report);

verus! {
// Start with a nonterminal snapshot. The sole terminal write occurs
// before enrollment, before recheck, before poll, or after first poll.
// Delayed detachment of an already visible zero is harmless.
fn retirement_wait<W>(cut:u8,waker:W)->(out:W)
    requires cut<=3,
    ensures out==waker,
{
    let mut q=BTreeMap::<u128,Option<W>>::new();
    let mut next=0u128;
    assert(fresh(q@,next));
    let mut ticket=book(&mut q,&mut next,None);
    if cut==1 {let _=detach(&mut q);}
    match pending_report(if cut<=1{0usize}else{1usize},ticket) {
        None=>{
            assert(cut<=1);
            assert(fresh(q@,next));
            let _=cancel(&mut q,ticket,next);
            assert(q@ =~= Map::<u128,Option<W>>::empty());
            waker
        },
        Some(id)=>{
            assert(cut>1 && id==ticket);
            if cut==2 {let _=detach(&mut q);}
            let result=poll_listener(&mut q,&mut ticket,Some(waker));
            if cut==2 {
                assert(result.is_err());
                match result { Err(w)=>w.unwrap(),Ok(w)=>{assert(false);w.unwrap()} }
            }else{
                assert(result.is_ok());
                let mut batch=detach(&mut q);
                let (_,held)=extract(&mut batch).unwrap();
                held.unwrap()
            }
        }
    }
}
}
