// The lock linearizes these operations. This client also checks payload
// conservation across full rejection, sealing, draining and disconnection.
use vstd::prelude::*;
use std::collections::VecDeque;
#[path = "../src/channel_steps.rs"]
mod channel_steps;
pub(crate) use channel_steps::{admit_input, commit, consume, permit_read, seal, TryRecvError, TrySendError};
verus! {
fn bounded_history<T>(first: T, second: T, overflow: T, late: T)
   -> (out: (Result<T,TryRecvError>, Result<T,TryRecvError>, Result<(),TrySendError<T>>, Result<(),TrySendError<T>>))
    ensures
        out.0 == Ok::<T,TryRecvError>(first),
        out.1 == Ok::<T,TryRecvError>(second),
        out.2 == Err::<(),_>(TrySendError::Full(overflow)),
        out.3 == Err::<(),_>(TrySendError::Closed(late)),
{
    let mut queue = VecDeque::new();
    let mut closed = false;
    let _ = commit(&mut queue, closed, 2, first);
    let _ = commit(&mut queue, closed, 2, second);
    let failed = commit(&mut queue, closed, 2, overflow);
    let fresh = seal(&mut closed);
    let repeated = seal(&mut closed);
    assert(fresh && !repeated);
    let rejected = commit(&mut queue, closed, 2, late);
    let a = consume(&mut queue, closed);
    let b = consume(&mut queue, closed);
    let empty = consume(&mut queue, closed);
    assert(empty == Err::<T,_>(TryRecvError::Closed));
    (a, b, failed, rejected)
}
}
fn main() {}

include!("../src/writer_steps.rs");
macro_rules! writers {
    (fn start_writer($n:ident: usize, $m:ident: usize) -> bool $begin:block
     fn pass_writer($w:ident: bool, $a:ident: usize, $b:ident: usize) -> bool $pass:block) => {
        verus! {
            fn start_writer($n:usize, $m:usize) -> (out:bool)
                ensures out == ($n == $m),
            $begin
            fn pass_writer($w:bool, $a:usize, $b:usize) -> (out:bool)
                ensures out == ($w && $a < $b),
            $pass
        }
    }
}
writer_steps!(writers);
verus! {
// With one full queue drained to any lower occupancy and enough waiting
// writers, servicing one selected sender per step fills all free space.
// Assumes no barging, cancellation or close during this service interval.
fn service_writers(queue: &mut VecDeque<usize>, limit: usize)
    requires old(queue)@.len() < limit,
    ensures final(queue)@.len() == limit,
        final(queue)@.take(old(queue)@.len() as int) == old(queue)@,
{
    let mut owed = start_writer(limit, limit);
    while owed
        invariant
            queue@.len() <= limit, owed == (queue@.len() < limit),
            old(queue)@.len() <= queue@.len(),
            queue@.take(old(queue)@.len() as int) == old(queue)@,
        decreases limit - queue@.len(),
    {
        let n = queue.len();
        let result = commit(queue, false, limit, n);
        assert(result.is_ok());
        assert(queue@.take(old(queue)@.len() as int) =~= old(queue)@);
        owed = pass_writer(true, queue.len(), limit);
    }
}
}

include!("../src/batch_steps.rs");
macro_rules! check_batch {
    (fn detach_batch<T>($q:ident:&mut VecDeque<T>,$o:ident:&mut VecDeque<T>)->bool $body:block) => {
        verus!{
            fn detach_batch<T>($q:&mut VecDeque<T>,$o:&mut VecDeque<T>)->(ok:bool)
                ensures ok <==> old($o)@.len()==0 && old($q)@.len()>0,
                    ok ==> final($o)@ == old($q)@ && final($q)@.len()==0,
                    !ok ==> final($o)@ == old($o)@ && final($q)@ == old($q)@,
            $body
        }
    }
}
batch_steps!(check_batch);

verus! {
// The capacity check happens before building the payload. The caller
// retains its original input on closure regardless of reservations.
// The receive side drains any remaining payloads even when every
// formerly available unit was reserved.
fn sealed_direct<P,T>(fifo:&mut VecDeque<T>,input:P,free:usize)
    ->(out:(TrySendError<P>,Result<T,TryRecvError>))
    ensures out.0==TrySendError::Closed(input),
        if old(fifo)@.len()>0 {
            out.1==Ok::<T,TryRecvError>(old(fifo)@[0])
            && final(fifo)@==old(fifo)@.drop_first()
        } else {
            out.1==Err::<T,_>(TryRecvError::Closed) && final(fifo)@==old(fifo)@
        },
{
    let rejected=match admit_input(true,free,input) {
        Err(reason)=>reason,
        Ok(unexpected)=>{assert(false);TrySendError::Full(unexpected)}
    };
    let allowed=permit_read(true,free);
    assert(allowed);
    let item=consume(fifo,true);
    (rejected,item)
}
}
