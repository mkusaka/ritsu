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
include!("../src/blocking_steps.rs");
use std::collections::VecDeque;
macro_rules! check_job {
    (fn finish_job<S,T,E>($s:ident:S,$r:ident:Result<T,E>)->Result<(S,T),(S,E)> $body:block) => {
        verus! {
            fn finish_job<S,T,E>($s:S,$r:Result<T,E>)->(out:Result<(S,T),(S,E)>)
                ensures match $r {
                    Ok(v)=>out==Ok::<_,(S,E)>(($s,v)),
                    Err(e)=>out==Err::<(S,T),_>(($s,e)),
                },
            $body
        }
    }
}
blocking_steps!(check_job);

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
    match finish_job(sender,result) {
        Ok((mut slot,value))=>{
            let discarded=match publish(&mut slot,value) {Ok(())=>None, Err(v)=>Some(v)};
            (slot,discarded,None)
        },
        Err((mut slot,payload))=>{
            let _=close(&mut slot);
            (slot,None,Some(payload))
        }
    }
}
}
