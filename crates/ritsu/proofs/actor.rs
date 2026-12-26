include!("channel.rs");
include!("../src/channel/actor_steps.rs");
use vstd::simple_pptr::PPtr;

macro_rules! checked_actor {
    (fn admitted<M,S,R>($x:ident:Result<(),(M,Option<S>)>,$r:ident:R)->Result<R,M> $body:block) => {
        verus! {
            fn admitted<M,S,R>($x:Result<(),(M,Option<S>)>,$r:R)->(out:Result<R,M>)
                ensures match $x {
                    Ok(())=>out==Ok::<R,M>($r),
                    Err((m,_))=>out==Err::<R,M>(m),
                },
            $body
        }
    }
}
actor_steps!(checked_actor);

mod response {
include!("../../verus-memory/proofs/publication.rs");
use vstd::simple_pptr::PPtr;

verus! {
// A reply can be rejected, discarded or consumed. Each outcome returns
// the same linear payload to exactly one owner. A dropped reply right
// turns a pending take into a terminal closed result.
pub fn complete<T>(value:T,cancel_before:bool,cancel_after:bool,abandon:bool)->(out:(T,bool))
    ensures out.0==value,out.1==(!cancel_before && !cancel_after && !abandon),
{
    let (payload,Tracked(owner))=PPtr::new(value);
    let mut slot=Slot::<PPtr<T>>::Empty;
    let attempt=take(&mut slot); assert(attempt==Err::<PPtr<T>,_>(TryTakeError::Empty));
    if cancel_before || abandon {let _=close(&mut slot);}
    let (returned,delivered)=if abandon {(payload,false)} else {
        match publish(&mut slot,payload) {
            Ok(())=>if cancel_after {
                match close(&mut slot) {
                    Slot::Full(item)=>(item,false),
                    _=>{assert(false);(payload,false)},
                }
            } else {(take(&mut slot).unwrap(),true)},
            Err(item)=>(item,false),
        }
    };
    let attempt=take(&mut slot); assert(attempt==Err::<PPtr<T>,_>(TryTakeError::Closed));
    (returned.into_inner(Tracked(owner)),delivered)
}
}
}

verus! {
// One accepted request survives a graceful seal. Rejecting admission
// cannot expose a receipt or leave an entry. The response terminal
// states use the production publication transitions.
fn request<M,R>(message:M,answer:R,closed:bool,before:bool,after:bool,abandon:bool)
    ->(out:(M,R,bool))
    ensures out.0==message,out.1==answer,out.2==(!closed && !before && !after && !abandon),
{
    let (payload,Tracked(owner))=PPtr::new(message);
    let mut q=VecDeque::new();
    let result=commit(&mut q,closed,1,(payload,Some(1u8)));
    let admission=match result {
        Ok(())=>Ok(()),
        Err(TrySendError::Closed(entry))=>Err(entry),
        Err(TrySendError::Full(entry))=>{assert(false);Err(entry)},
    };
    let mut sealed=closed;
    let _=seal(&mut sealed);
    match admitted(admission,1u8) {
        Err(item)=>{
            assert(closed && q@.len()==0);
            (item.into_inner(Tracked(owner)),answer,false)
        }
        Ok(receipt)=>{
            assert(!closed);
            let (item,port)=consume(&mut q,sealed).unwrap();
            assert(port==Some(receipt) && q@.len()==0);
            let (returned,delivered)=response::complete(answer,before,after,abandon);
            (item.into_inner(Tracked(owner)),returned,delivered)
        }
    }
}
}
