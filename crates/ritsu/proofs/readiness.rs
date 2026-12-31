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

macro_rules! check_generation {
    (#[allow(dead_code)] fn advance_report($w:ident:usize)->usize $advance:block
     fn unchanged($m:ident:Option<usize>,$c:ident:usize)->bool $same:block) => {
        verus! {
            fn advance_report($w:usize)->(out:usize)
                ensures out == if $w == usize::MAX { $w as int } else { $w + 1 },
            $advance
            fn unchanged($m:Option<usize>,$c:usize)->(out:bool)
                ensures out <==> $m == Some($c) && $c < usize::MAX,
            $same
        }
    };
}
generation_steps!(check_generation);

verus! {
// All reports visible between consecutive observations on this direction.
fn reports(start:usize, count:usize)->(out:usize)
    ensures out >= start, count > 0 ==> out > start || out == usize::MAX,
        count == 0 ==> out == start,
{
    let mut word = start;
    let mut i = 0usize;
    while i < count
        invariant word >= start, i <= count,
            i > 0 ==> word > start || word == usize::MAX,
            i == 0 ==> word == start,
        decreases count - i,
    {
        word = advance_report(word);
        i += 1;
    }
    word
}
}

macro_rules! check_drain {
    (fn report_read($w:ident:usize,$stop:ident:bool)->usize $report:block
     fn drain_read($s:ident:usize,$n:ident:usize,$a:ident:usize)->Option<usize> $clear:block) => {
        verus! {
            fn report_read($w:usize,$stop:bool)->(out:usize)
                ensures out % 2 == 0,
                    $w < usize::MAX - 1 ==> out > $w,
                    $stop || $w >= usize::MAX - 2 ==> out == usize::MAX - 1,
                    !$stop && $w < usize::MAX - 2 ==> out / 2 == $w / 2 + 1,
            $report
            fn drain_read($s:usize,$n:usize,$a:usize)->(out:Option<usize>)
                ensures out.is_some() <==> ($s < usize::MAX - 1 && $s % 2 == 0
                    && 0 < $n < $a < 1073741824),
                    out.is_some() ==> out.unwrap() == $s + 1 && out.unwrap() % 2 == 1
                        && out.unwrap() / 2 == $s / 2,
            $clear
        }
    };
}
drain_steps!(check_drain);

verus! {
// One atomic modification order. A later matching drain may consume the report.
fn racing_report(seen:usize, current:usize, stop:bool, n:usize, asked:usize)
    requires seen <= current,
{
    let reported = report_read(current, stop);
    let mut word = reported;
    if let Some(next) = drain_read(seen, n, asked) {
        if word == seen { word = next; }
        let after = report_read(next, stop);
        assert(after % 2 == 0 && after > seen);
    }
    assert(word == reported && word % 2 == 0);
    if stop {
        let later = report_read(word, false);
        let drain = drain_read(later, n, asked);
        assert(drain.is_none());
    }
}
}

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
