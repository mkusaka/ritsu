// The production retain and release decisions operate on the pre-state of
// each RMW. vstd models the cuts below with sequentially consistent atomics.
use vstd::prelude::*;
use vstd::simple_pptr::PPtr;
use vstd::atomic::PAtomicUsize;
include!("../src/strong_steps.rs");

macro_rules! checked {
    (fn retained($n:ident:usize) -> Option<usize> $body:block
     fn owns_allocation($m:ident:usize) -> bool $test:block) => {
        verus! {
            fn retained($n:usize) -> (out:Option<usize>)
                ensures out.is_some() <==> 0 < $n < usize::MAX,
                    out.is_some() ==> out.unwrap() == $n + 1,
            $body
            fn owns_allocation($m:usize) -> (out:bool)
                ensures out == ($m == 1),
            $test
        }
    };
}
strong_steps!(checked);

verus! {
// The pointer permission is linear. Retain and nonfinal release may
// borrow it but only the final release consumes it. The sequence below
// covers any finite number of valid interleaved successful operations.
fn lifetime<T>(value:T, trace:Vec<bool>) -> (out:T)
    ensures out == value,
{
    let (counter, Tracked(mut credits)) = PAtomicUsize::new(1);
    let (p, Tracked(perm)) = PPtr::new((counter, value));
    let mut i = 0usize;
    let mut owners = 1usize;
    while i < trace.len()
        invariant
            i <= trace.len(), owners > 0,
            perm.pptr() == p, perm.is_init(), perm.value().1 == value,
            credits.id() == perm.value().0.id(), credits.value() == owners,
        decreases trace.len() - i,
    {
        let cell = p.borrow(Tracked(&perm));
        if trace[i] {
            let previous = cell.0.load(Tracked(&credits));
            let permission=Tracked(&mut credits);
            if let Some(res)=retain_attempt!(previous,next,
                cell.0.compare_exchange(permission,previous,next)) {
                assert(res == Ok::<usize,usize>(owners));
                owners += 1;
            }
        } else if owners > 1 {
            let old = cell.0.fetch_sub(Tracked(&mut credits), 1);
            let release = owns_allocation(old);
            assert(!release);
            owners -= 1;
        }
        i += 1;
    }
    while owners > 1
        invariant
            owners > 0, perm.pptr() == p, perm.is_init(), perm.value().1 == value,
            credits.id() == perm.value().0.id(), credits.value() == owners,
        decreases owners,
    {
        let cell = p.borrow(Tracked(&perm));
        let old = cell.0.fetch_sub(Tracked(&mut credits), 1);
        let release = owns_allocation(old);
        assert(!release);
        owners -= 1;
    }
    let cell = p.borrow(Tracked(&perm));
    let old = cell.0.fetch_sub(Tracked(&mut credits), 1);
    let release = owns_allocation(old);
    assert(release && credits.value() == 0);
    let resurrect = retained(0);
    assert(resurrect.is_none());
    let (_, result) = p.into_inner(Tracked(perm));
    result
}
}
fn main() {}
verus! {
// A stale retain observes a competing increment on failure. No credit is
// minted on failure. Retrying from the returned count can succeed.
fn raced_retain() {
    let (count, Tracked(mut credits)) = PAtomicUsize::new(1);
    let first = count.load(Tracked(&credits));
    let next = retained(first).unwrap();
    let won = count.compare_exchange(Tracked(&mut credits), first, next);
    assert(won.is_ok());
    let failed = count.compare_exchange(Tracked(&mut credits), first, next);
    assert(failed == Err::<usize,usize>(2) && credits.value() == 2);
    let observed = failed.unwrap_err();
    let retry = retained(observed).unwrap();
    let won = count.compare_exchange(Tracked(&mut credits), observed, retry);
    assert(won.is_ok() && credits.value() == 3);
}
}
