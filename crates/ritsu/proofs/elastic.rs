use std::collections::VecDeque;
use vstd::prelude::*;
include!("../src/blocking/elastic_steps.rs");

macro_rules! checked_elastic {
    (fn needs_worker($q:ident:usize,$i:ident:usize,$n:ident:usize,$m:ident:usize)->bool $grow:block
     fn started_counts($t:ident:usize,$a:ident:usize)->(usize,usize) $start:block
     fn retired_counts($r:ident:usize,$b:ident:usize)->(usize,usize) $retire:block
     fn offer_job<J>($f:ident:&mut VecDeque<J>,$job:ident:J) $offer:block
     fn take_job<J>($g:ident:&mut VecDeque<J>)->Option<J> $take:block
     fn timeout_exit($x:ident:bool,$e:ident:bool)->bool $exit:block) => {
        verus! {
            fn needs_worker($q:usize,$i:usize,$n:usize,$m:usize)->(out:bool)
                ensures out==($q>=$i && $n<$m),
            $grow
            fn started_counts($t:usize,$a:usize)->(out:(usize,usize))
                requires $a<=$t<usize::MAX,
                ensures out.0==$t+1,out.1==$a+1,
            $start
            fn retired_counts($r:usize,$b:usize)->(out:(usize,usize))
                requires 0<$b<=$r,
                ensures out.0+1==$r,out.1+1==$b,
            $retire
            fn offer_job<J>($f:&mut VecDeque<J>,$job:J)
                ensures final($f)@==old($f)@.push($job),
            $offer
            pub(crate) fn take_job<J>($g:&mut VecDeque<J>)->(out:Option<J>)
                ensures if old($g)@.len()>0 {
                    out==Some(old($g)@[0]) && final($g)@==old($g)@.drop_first()
                } else {out.is_none() && final($g)@==old($g)@},
            $take
            fn timeout_exit($x:bool,$e:bool)->(out:bool)
                ensures out==($x && $e),
            $exit
        }
    };
}
elastic_steps!(checked_elastic);

verus! {
fn admit<J,P>(q:&mut VecDeque<(J,P)>,entry:(J,P),idle:usize,threads:usize,
    limit:usize,refused:bool)->(out:(usize,usize,Option<(J,P)>))
    requires limit>0,idle<=threads,old(q)@.len()>0 ==> threads>0,
    ensures out.1<=out.0,out.0==threads || (out.0==threads+1 && out.0<=limit),
        out.2.is_some()==(refused && threads==0),
        if out.2.is_some() {out.2==Some(entry) && final(q)@==old(q)@}
        else {out.0>0 && final(q)@==old(q)@.push(entry)},
{
    let mut counts=(threads,idle);
    if needs_worker(q.len(),idle,threads,limit) {
        if refused {
            if threads==0 {return (threads,idle,Some(entry));}
        } else {counts=started_counts(threads,idle);}
    }
    offer_job(q,entry);
    (counts.0,counts.1,None)
}

// A timeout is only an observation made by the Condvar. Queue state
// at reacquisition determines whether the worker can actually exit.
fn after_wait<J>(q:&VecDeque<J>,expired:bool,threads:usize,idle:usize)
    ->(out:(usize,usize))
    requires 0<idle<=threads,
    ensures out.1<=out.0,q@.len()>0 ==> out==(threads,idle) && out.0>0,
        out.0==0 ==> q@.len()==0,
        (out.0<threads)==(expired && q@.len()==0),
{
    if timeout_exit(expired,q.len()==0) {
        retired_counts(threads,idle)
    } else {(threads,idle)}
}
}
verus! {
// A lower limit can retire an excess worker only after it observes an
// empty FIFO. A claimed job carries the semaphore permit out of the lock.
pub(crate) fn serve<J,P>(q:&mut VecDeque<(J,P)>,threads:usize,idle:usize,limit:usize)
    ->(out:(usize,usize,Option<(J,P)>))
    requires 0<idle<=threads,limit>0,
    ensures out.1<=out.0,
        if old(q)@.len()>0 {
            out.0==threads && out.1+1==idle && out.2==Some(old(q)@[0])
            && final(q)@==old(q)@.drop_first()
        } else {
            out.2.is_none() && final(q)@==old(q)@
            && if threads>limit {out.0+1==threads && out.1+1==idle}
                else {out.0==threads && out.1==idle}
        },
{
    if let Some(entry)=take_job(q) {
        (threads,idle-1,Some(entry))
    } else if threads>limit {
        let counts=retired_counts(threads,idle);
        (counts.0,counts.1,None)
    } else {(threads,idle,None)}
}
}
fn main() {}
