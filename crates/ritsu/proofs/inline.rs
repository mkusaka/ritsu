// The linear PPtr tracks payload identity until retirement. It represents
// the worker permission, not the Arc allocation held by other handles.
include!("../../verus-async/proofs/remote.rs");
use vstd::simple_pptr::PPtr;
include!("../src/runtime/reply/inline_steps.rs");
macro_rules! checked_inline {
    (fn settle_inline<C,R>($c:ident:&mut Option<C>, $o:ident:Option<R>) -> Option<(C,R)> $b:block) => {
        verus! {
            fn settle_inline<C,R>($c:&mut Option<C>, $o:Option<R>) -> (out:Option<(C,R)>)
                requires old($c).is_some(),
                ensures match $o {
                    Some(value) => out == Some((old($c).unwrap(),value)) && final($c).is_none(),
                    None => out.is_none() && *final($c) == *old($c),
                },
            $b
        }
    }
}
inline_steps!(checked_inline);
verus! {
pub fn settle_after_pending<T>(id:u64, polls:usize, value:T, cancelled:bool, abandoned:bool)
    -> (out:(u64,Option<T>,Option<T>))
    ensures
        out.0 == id,
        out.1 == (if cancelled || abandoned {None} else {Some(value)}),
        out.2 == (if !cancelled && abandoned {Some(value)} else {None}),
{
    let (p, Tracked(perm)) = PPtr::new(id);
    let mut credit = Some(p);
    let mut worker = Some(None::<u8>);
    let mut i=0usize;
    while i < polls
        invariant
            i <= polls, worker.is_some(), credit == Some(p),
            perm.pptr() == p, perm.is_init(), perm.value() == id,
        decreases polls-i,
    {
        let (run, _) = arm(&mut worker, 1);
        assert(run);
        let marker = p.borrow(Tracked(&perm));
        assert(*marker == id);
        let pending = settle_inline(&mut credit,None::<Option<T>>);
        assert(pending.is_none());
        i+=1;
    }
    let mut slot = Slot::<Option<T>,u8>::Waiting(None);
    if cancelled {
        let _ = disarm(&mut worker);
    }
    let (run, _) = arm(&mut worker, 2);
    if abandoned {
        let _ = disarm(&mut worker);
        let _ = withdraw(&mut slot);
    }
    let outcome = if run {Some(value)} else {None};
    let (retiring, result) = settle_inline(&mut credit,Some(outcome)).unwrap();
    assert(credit.is_none());
    let retired = retiring.into_inner(Tracked(perm));
    let _ = disarm(&mut worker);
    let published=finish(&mut slot,result);
    if abandoned {
        assert(slot == Slot::<Option<T>,u8>::Taken);
        (retired,None,published.unwrap_err())
    } else {
        assert(published.is_ok());
        match withdraw(&mut slot) {
            Slot::Finished(v) => (retired,v,None),
            _ => {assert(false); (retired,None,None)}
        }
    }
}
}
