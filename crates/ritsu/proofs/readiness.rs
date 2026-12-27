// Readiness authority and initialized allocation transfer.
use vstd::prelude::*;
include!("../src/io/readiness_steps.rs");
include!("../src/io/buffer_pool_steps.rs");

macro_rules! check {
    (fn next_token($n:ident:u64)->Option<u64> $next:block
     fn wait_if_registered<T>($l:ident:&mut Option<T>)->Option<T> $take:block
     fn retry_interest<T,E>($reg:ident:&mut Option<T>, $f:ident:Option<E>) -> Result<Option<T>,E> $retry:block
     fn retry_interrupted<E>($failure:ident:Option<E>)->Result<(),E> $intr:block
     fn directions($r:ident:bool,$w:ident:bool,$e:ident:bool)->(bool,bool) $dirs:block) => {
        verus! {
            fn next_token($n:u64)->(out:Option<u64>)
                ensures out.is_none() <==> $n == u64::MAX,
                    out.is_some() ==> out.unwrap() as int == $n as int + 1,
            $next
            fn wait_if_registered<T>($l:&mut Option<T>)->(out:Option<T>)
                ensures out == *old($l), final($l).is_none(),
            $take
            fn retry_interest<T,E>($reg:&mut Option<T>, $f:Option<E>) -> (out:Result<Option<T>,E>)
                ensures match $f {
                    Some(e) => out == Err(e) && *final($reg) == *old($reg),
                    None => out == Ok(*old($reg)) && final($reg).is_none(),
                }
            $retry
            fn retry_interrupted<E>($failure:Option<E>)->(out:Result<(),E>)
                ensures out==match $failure { Some(e)=>Err(e), None=>Ok(()) },
            $intr
            fn directions($r:bool,$w:bool,$e:bool)->(out:(bool,bool))
                ensures out.0 <==> $r || $e, out.1 <==> $w || $e,
            $dirs
        }
    };
    (fn checkout<T>($a:ident:&mut Vec<T>)->Option<T> $pop:block
     fn recycle<T>($b:ident:&mut Vec<T>,$v:ident:T) $push:block) => {
        verus! {
            fn checkout<T>($a:&mut Vec<T>)->(out:Option<T>)
                requires old($a)@.len() > 0,
                ensures out == Some(old($a)@.last()),final($a)@ == old($a)@.drop_last(),
            $pop
            fn recycle<T>($b:&mut Vec<T>,$v:T)
                requires old($b)@.len() < usize::MAX,
                ensures final($b)@ == old($b)@.push($v),
            $push
        }
    };
}
readiness_steps!(check);
pool_steps!(check);

verus! {
fn reuse(stale:u64, previous:u64, listener:u64)
    requires stale <= previous,
{
    if let Some(token) = next_token(previous) {
        assert(stale < token);
        let mut registration = None::<u64>;
        let first = wait_if_registered(&mut registration);
        assert(first.is_none());
        registration=Some(listener);
        let retry=wait_if_registered(&mut registration);
        assert(retry == Some(listener));
        let again=wait_if_registered(&mut registration);
        assert(again.is_none());
    }
}

// Cut 0 is failure before retry, 1 before subscription, 2 before
// the subscribed recheck, 3 after the recheck. The last case relies on
// Event retaining a notification between listen and first poll.
fn terminal_retry<T>(cut:u8, ticket:T)
    requires cut<=3,
{
    let mut listener = None::<T>;
    let first = retry_interest(&mut listener,if cut==0 {Some(5u8)} else {None});
    if cut==0 { assert(first == Err(5u8)); return; }
    assert(first == Ok(None));
    listener = Some(ticket);
    let second = retry_interest(&mut listener,if cut<=2 {Some(5u8)} else {None});
    if cut<=2 {
        assert(second == Err(5u8));
        assert(listener == Some(ticket));
    } else {
        assert(second == Ok(Some(ticket)));
        assert(listener.is_none());
    }
}

fn round_trip<T>(pool:&mut Vec<T>)
    requires old(pool)@.len()>0, old(pool)@.len() <= usize::MAX,
    ensures final(pool)@ == old(pool)@,
{
    let buffer=checkout(pool).unwrap();
    recycle(pool,buffer);
    assert(pool@ =~= old(pool)@);
}
}
fn main(){}

macro_rules! checked_shutdown {
    (fn may_stop($n:ident:usize,$w:ident:bool,$f:ident:bool)->bool $body:block
     fn is_stop($t:ident:u64)->bool $test:block
     fn publish_stop($s:ident:&AtomicBool) {$target:ident.store($value:expr,Ordering::Release);}
     fn stop_requested($r:ident:&AtomicBool)->bool {$read:ident.load(Ordering::Acquire)}) => {
        verus! {
            fn may_stop($n:usize,$w:bool,$f:bool)->(out:bool)
                ensures out <==> $n==2 && !$w && !$f,
            $body
            fn is_stop($t:u64)->(out:bool)
                ensures out <==> $t==0,
            $test

            // SC projection. The interrupt is ordered after publication.
            // Event delivery and any causal synchronization from the kernel
            // are separate premises for a worker that observes the event.
            fn stop_history(trace:&[bool])->(seen:bool)
                ensures seen <==> exists|i:int|0<=i<trace.len() && #[trigger] trace@[i],
            {
                let (flag,Tracked(mut perm))=vstd::atomic::PAtomicBool::new(false);
                let mut i=0usize;
                while i<trace.len()
                    invariant i<=trace.len(),perm.id()==flag.id(),
                        perm.value()==(exists|j:int|0<=j<i && #[trigger] trace@[j]),
                    decreases trace.len()-i,
                {
                    if trace[i] {
                        let $s=&flag;
                        $target.store(Tracked(&mut perm),$value);
                        assert(perm.value());
                    }
                    proof {
                        if exists|j:int|0<=j<i+1 && #[trigger] trace@[j] {
                            let j=choose|j:int|0<=j<i+1 && #[trigger] trace@[j];
                            if j<i {assert(exists|k:int|0<=k<i && #[trigger] trace@[k]);}
                            else {assert(j==i);}
                        }
                    }
                    i+=1;
                }
                let $r=&flag;
                $read.load(Tracked(&perm))
            }
        }
    };
}
shutdown_steps!(checked_shutdown);
verus! {
// The registry mutex prevents new clients of this worker during its
// removal. Registry and worker each hold a reference on a live ring.
fn registration_or_stop(owners:usize,clients:usize,high:u64,on_worker:bool,failed:bool)
    requires !failed ==> owners==clients+2,
{
    if may_stop(owners,on_worker,failed) {
        assert(clients==0 && !failed && !on_worker);
    }
    if let Some(token)=next_token(high) {
        let stop=is_stop(token);
        assert(!stop);
    }
}
}
