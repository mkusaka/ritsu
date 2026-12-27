// Results of a local job and the wake route of a remote one.
include!("../../verus-async/proofs/remote.rs");
include!("../../verus-async/proofs/shared/receipt.rs");
use vstd::simple_pptr::PPtr;
include!("shared/cleanup.rs");
include!("../src/output_steps.rs");
macro_rules! checked_output {
    (fn settle_output<S,R>($c:ident:&mut Option<S>, $o:ident:Option<R>) -> Option<(S,R)> $b:block) => {
        verus! {
            fn settle_output<S,R>($c:&mut Option<S>, $o:Option<R>) -> (out:Option<(S,R)>)
                requires old($c).is_some(),
                ensures match $o {
                    Some(value) => out == Some((old($c).unwrap(),value)) && final($c).is_none(),
                    None => out.is_none() && *final($c) == *old($c),
                },
            $b
        }
    }
}
output_steps!(checked_output);

verus! {
// The local output adapter preserves the sender on failed pinned cleanup.
// Its destructor publishes cancellation. Successful cleanup instead moves
// sender and value together to the completion callback.
fn local_output<T,S>(value:T, sender:S, clean:bool) -> (out:(T,S,bool))
    ensures out==(value,sender,clean),
{
    let (p,Tracked(v))=PPtr::new(value);
    let (s,Tracked(w))=PPtr::new(sender);
    let mut pending=Some(s);
    let (deliver,rejected)=after_cleanup(Some(p),None,clean);
    let action=settle_output(&mut pending,deliver);
    let (payload,route,sent)=if clean {
        assert(pending.is_none() && rejected.is_none());
        let (sender,value)=action.unwrap();
        (value,sender,true)
    } else {
        assert(action.is_none());
        (rejected.unwrap().unwrap(),pending.take().unwrap(),false)
    };
    assert(pending.is_none());
    (payload.into_inner(Tracked(v)),route.into_inner(Tracked(w)),sent)
}
}

verus! {
// will_wake need only be sound on positive answers. A false negative
// replaces the registration and returns the previous owned reference.
fn replace_route(previous:u64,next:u64,same:bool,early:bool)->(out:Option<u64>)
    requires same ==> previous==next,
    ensures out==if early {None} else {Some(next)},
{
    let mut worker=Some(Some(previous));
    if early {
        let captured=disarm(&mut worker);
        assert(captured==Some(previous));
    }
    let run=match worker_plan(&worker,same) {
        Some(active)=>active,
        None=>{
            let (active,retired)=arm(&mut worker,next);
            assert(retired==Some(previous));
            active
        }
    };
    assert(run==!early);
    let target=disarm(&mut worker);
    let repeated=disarm(&mut worker);
    assert(repeated.is_none());
    target
}
}
