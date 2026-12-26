// Arc::get_mut checks whether the cached route can be recycled.
// The private Signal type has no weak handle API. Model every escaped
// abort handle and waker as an additional strong owner of the gate.
include!("ticket_route.rs");
include!("../src/ticket_owner.rs");
use vstd::simple_pptr::PPtr;
use vstd::atomic::PAtomicUsize;
macro_rules! checked_reset {
    (fn reset_route<T>($g:ident:&mut T,$a:ident:&mut bool,$idle:ident:T) $body:block) => {
        verus! {
            fn reset_route<T>($g:&mut T,$a:&mut bool,$idle:T)
                ensures *final($g)==$idle,!*final($a),
            $body
        }
    }
}
reset_steps!(checked_reset);
macro_rules! checked_post {
    ($i:item $q:item $r:item fn publish_wake($v:ident:u8)->bool $step:block $other:item) => {
        verus! {
            $i $q $r
            fn publish_wake($v:u8)->(out:bool)
                ensures out==($v==IDLE),
            $step
        }
    }
}
gate_steps!(checked_post);
verus! {
fn after_retirement(old:u8,mut aborted:bool,escaped:usize,exclusive:bool)->(out:(bool,bool))
    requires RETIRED<=old<=3,escaped<usize::MAX,exclusive==(escaped==0),
    ensures out.0==exclusive,out.1,escaped>0 ==> !out.0,
{
    let (counter,Tracked(mut counts))=PAtomicUsize::new(escaped+1);
    let (gate,Tracked(mut right))=PPtr::new(old);
    let mut cache=Some(gate);
    let previous=cache.take().unwrap();
    let owners=counter.load(Tracked(&counts));
    let reuse=if cfg!(alias_reset_control) {true} else {exclusive};
    let posted=if reuse {
        assert(owners==1);
        let token=previous.borrow_mut(Tracked(&mut right));
        reset_route(token,&mut aborted,IDLE);
        let embedded=install_route(&mut cache,Some(previous));
        let chosen=*selected_route(&cache,embedded).unwrap();
        let before=counter.fetch_sub(Tracked(&mut counts),1);
        assert(before==1 && counts.value()==0);
        let now=chosen.into_inner(Tracked(right));
        assert(!aborted);
        publish_wake(now)
    } else {
        let (fresh,Tracked(mut current))=PPtr::new(IDLE);
        proof {current.is_distinct(&right);}
        let embedded=install_route(&mut cache,Some(fresh));
        let chosen=*selected_route(&cache,embedded).unwrap();
        assert(chosen!=previous);
        let now=chosen.into_inner(Tracked(current));
        let stale=publish_wake(*previous.borrow(Tracked(&right)));
        assert(!stale);
        let before=counter.fetch_sub(Tracked(&mut counts),1);
        assert(before>1);
        // The external owners discharge their credits before reclamation.
        let rest=counter.fetch_sub(Tracked(&mut counts),escaped);
        assert(rest==escaped && counts.value()==0);
        let retired=previous.into_inner(Tracked(right));
        assert(retired==old);
        publish_wake(now)
    };
    (reuse,posted)
}
}

verus! {
// The slot receives a clone before publication. Private admission
// immediately discards the returned abort handle.
fn copied_signal(counter:&PAtomicUsize,Tracked(c):Tracked<&mut vstd::atomic::PermissionUsize>,
        signal:PPtr<u8>)->(out:PPtr<u8>)
    requires old(c).id()==counter.id(),old(c).value()==1,
    ensures final(c).id()==counter.id(),final(c).value()==2,out==signal,
{
    let previous=counter.fetch_add(Tracked(&mut *c),1);
    assert(previous==1);
    signal
}
fn export_signal(public:bool)->(owners:usize)
    ensures owners==if public {2int} else {1int},
{
    let (gate,Tracked(right))=PPtr::new(IDLE);
    let (counter,Tracked(mut count))=PAtomicUsize::new(1);
    let mut cache=None;
    let copy=copied_signal(&counter,Tracked(&mut count),gate);
    let embedded=install_route(&mut cache,Some(copy));
    let active=*selected_route(&cache,embedded).unwrap();
    let posted=publish_wake(*active.borrow(Tracked(&right)));
    assert(posted);
    let handle=if public {Some(gate)} else {
        let n=counter.fetch_sub(Tracked(&mut count),1);
        assert(n==2);
        None
    };
    let owners=counter.load(Tracked(&count));
    if let Some(extra)=handle {
        assert(extra==active);
        let n=counter.fetch_sub(Tracked(&mut count),1);
        assert(n==2);
    }
    let n=counter.fetch_sub(Tracked(&mut count),1);
    assert(n==1 && count.value()==0);
    let _=active.into_inner(Tracked(right));
    owners
}
}
