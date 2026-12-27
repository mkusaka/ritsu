// Each queue element represents the reply capability captured by the
// closure. The job's result is an input, including the unwind branch.
mod jobs {
    include!("channel.rs");
    verus! {
        pub fn admit<S>(queue:&mut VecDeque<S>,closed:bool,capacity:usize,value:S)->(out:Option<S>)
            requires old(queue)@.len()<=capacity,
            ensures out.is_none() <==> !closed && old(queue)@.len()<capacity,
                out.is_none() ==> final(queue)@==old(queue)@.push(value),
                out.is_some() ==> final(queue)@==old(queue)@ && out==Some(value),
        {
            match commit(queue,closed,capacity,value) {
                Ok(())=>None,
                Err(TrySendError::Full(v))=>Some(v),
                Err(TrySendError::Closed(v))=>Some(v),
            }
        }

        pub fn dispatch<S>(queue:&mut VecDeque<S>,closed:bool)->(sender:S)
            requires old(queue)@.len()>0,
            ensures sender==old(queue)@[0],
                final(queue)@==old(queue)@.subrange(1,old(queue)@.len() as int),
        {
            consume(queue,closed).unwrap()
        }
    }
}
include!("../../verus-memory/proofs/publication.rs");
#[path = "../src/blocking_steps.rs"]
mod blocking_steps;
use blocking_steps::finish_job;
use std::collections::VecDeque;

verus! {
fn complete<T,E>(queue:&mut VecDeque<Slot<T>>,closed:bool,result:Result<T,E>)
    ->(out:(Slot<T>,Option<T>,Option<E>))
    requires old(queue)@.len()>0, !(old(queue)@[0] is Full),
    ensures final(queue)@==old(queue)@.subrange(1,old(queue)@.len() as int),
        match result {
            Ok(v)=>out.2.is_none() && if old(queue)@[0] is Empty {
                out.0==Slot::Full(v) && out.1.is_none()
            } else {
                out.0==Slot::<T>::Closed && out.1==Some(v)
            },
            Err(e)=>out.0==Slot::<T>::Closed && out.1.is_none() && out.2==Some(e),
        },
{
    let sender=jobs::dispatch(queue,closed);
    settle(sender,result)
}

fn settle<T,E>(sender:Slot<T>,result:Result<T,E>)->(out:(Slot<T>,Option<T>,Option<E>))
    requires !(sender is Full),
    ensures match result {
        Ok(v)=>out.2.is_none() && if sender is Empty {
            out.0==Slot::Full(v) && out.1.is_none()
        } else {
            out.0==Slot::<T>::Closed && out.1==Some(v)
        },
        Err(e)=>out.0==Slot::<T>::Closed && out.1.is_none() && out.2==Some(e),
    },
{
    finish_job(sender,result,
        |input:Slot<T>,value:T| -> (out:(Slot<T>,Option<T>,Option<E>))
            requires !(input is Full),
            ensures out.2.is_none() && if input is Empty {
                out.0==Slot::Full(value) && out.1.is_none()
            } else {
                out.0==Slot::<T>::Closed && out.1==Some(value)
            },
        {
            let mut slot=input;
            let discarded=match publish(&mut slot,value) {Ok(())=>None, Err(v)=>Some(v)};
            (slot,discarded,None)
        },
        |input:Slot<T>,payload:E| -> (out:(Slot<T>,Option<T>,Option<E>))
            requires !(input is Full),
            ensures out.0==Slot::<T>::Closed && out.1.is_none() && out.2==Some(payload),
        {
            let mut slot=input;
            let _=close(&mut slot);
            (slot,None,Some(payload))
        })
}
}
