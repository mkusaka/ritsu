// A worker clears its rescan request, scans and then parks. A publisher
// sets the request and then unparks. Neither may assume the other waits.
//
// Proved for any number of publishers and every interleaving of their
// atomic steps: once the worker has cleared the request, a new request
// implies a park token or a publisher that has yet to unpark. The worker
// therefore cannot stay blocked on a request that nobody will signal.
//
// Assumed: sequential consistency, the documented one-bit park token, and
// that a publisher reaches its unpark. Not covered: the loop in
// ticket_pool.rs, which must call take between two parks, and the
// visibility of the published work, which irc11/worker_rescan.rs checks.
use vstd::prelude::*;
use vstd::atomic::*;
use vstd::invariant::*;
use vstd::resource::ghost_var::*;
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
use vstd::resource::Loc;
include!("../src/runtime/rescan_steps.rs");

verus! {
tracked struct Shared {
    request:PermissionBool,
    token:PermissionBool,
    // One entry per publisher between its swap and its unpark.
    waking:GhostMapAuth<nat,()>,
    issued:Ghost<nat>,
    // True from take until the next return from park.
    armed:GhostVarAuth<bool>,
}
ghost struct Ids {request:AtomicCellId,token:AtomicCellId,waking:Loc,armed:Loc}
struct Protocol;
spec fn covered(s:Shared)->bool {
    s.armed@ && s.request.value() ==> s.token.value() || !s.waking@.dom().is_empty()
}
impl InvariantPredicate<Ids,Shared> for Protocol {
    closed spec fn inv(k:Ids,s:Shared)->bool {
        &&& s.request.id()==k.request && s.token.id()==k.token
        &&& s.waking.id()==k.waking && s.armed.id()==k.armed
        &&& forall|i:nat| #[trigger] s.waking@.contains_key(i) ==> i<s.issued@
        &&& covered(s)
    }
}

struct Rescan {
    requested:PAtomicBool,
    // Stands for std::thread::Thread. unpark sets it, park waits for it.
    owner:PAtomicBool,
    shared:Tracked<AtomicInvariant<Ids,Shared,Protocol>>,
}
impl Rescan {
    spec fn wf(&self)->bool {
        self.shared@.constant().request==self.requested.id()
            && self.shared@.constant().token==self.owner.id()
    }
}
}

verus! {
enum Ordering {Acquire,AcqRel}

// The duty to unpark, from the request until the signal.
tracked struct Publisher {right:Option<GhostPointsTo<nat,()>>}

// The two roles of the latch. The production macros call swap on it.
struct Request<'a>(&'a Rescan);
struct Take<'a>(&'a Rescan);
impl<'a> Request<'a> {
    fn swap(&self,on:bool,order:Ordering,Tracked(p):Tracked<&mut Publisher>)
        ->(old:bool)
        requires self.0.wf(),on,order==Ordering::AcqRel,
        ensures final(p).right.is_some(),final(p).right.unwrap().id()==self.0.shared@.constant().waking,
    {
        let previous;
        open_atomic_invariant!(self.0.shared.borrow() => s => {
            previous=self.0.requested.swap(Tracked(&mut s.request),on);
            proof {
                let id=s.issued@;
                p.right=Some(s.waking.insert(id,()));
                s.issued@=id+1;
                assert(s.waking@.dom().contains(id));
            }
        });
        previous
    }
}
impl<'a> Take<'a> {
    fn swap(&self,on:bool,order:Ordering,Tracked(worker):Tracked<&mut GhostVar<bool>>)->(out:bool)
        requires self.0.wf(),!on,order==Ordering::Acquire,
            old(worker).id()==self.0.shared@.constant().armed,
        ensures final(worker).id()==old(worker).id(),final(worker)@,
    {
        let out;
        open_atomic_invariant!(self.0.shared.borrow() => s => {
            out=self.0.requested.swap(Tracked(&mut s.request),on);
            proof {s.armed.update(worker,true);}
        });
        out
    }
}
impl Rescan {
    // Only a publisher that has made its request may signal it.
    fn unpark(&self,Tracked(p):Tracked<&mut Publisher>)
        requires self.wf(),old(p).right.is_some(),
            old(p).right.unwrap().id()==self.shared@.constant().waking,
        ensures final(p).right.is_none(),
    {
        open_atomic_invariant!(self.shared.borrow() => s => {
            self.owner.store(Tracked(&mut s.token),true);
            proof {s.waking.delete_points_to(p.right.tracked_take());}
        });
    }
    fn publish(&self)
        requires self.wf(),
    {
        let tracked mut right=Publisher{right:None};
        let latch=Request(self);
        let _=request_rescan!(latch,verus_exec_expr!(self.unpark(Tracked(&mut right))),
            verus_exec_expr!(Tracked(&mut right)));
    }
    fn take(&self,Tracked(worker):Tracked<&mut GhostVar<bool>>)->(out:bool)
        requires self.wf(),old(worker).id()==self.shared@.constant().armed,
        ensures final(worker).id()==old(worker).id(),final(worker)@,
    {
        let latch=Take(self);
        take_rescan!(latch,verus_exec_expr!(Tracked(&mut *worker)))
    }
}
}

verus! {
impl Rescan {
    fn new()->(out:(Self,Tracked<GhostVar<bool>>))
        ensures out.0.wf(),out.1@.id()==out.0.shared@.constant().armed,!out.1@@,
    {
        let (requested,Tracked(request))=PAtomicBool::new(false);
        let (owner,Tracked(token))=PAtomicBool::new(false);
        let tracked (waking,_)=GhostMapAuth::new(Map::<nat,()>::empty());
        let tracked (armed,worker)=GhostVarAuth::new(false);
        let ghost ids=Ids{request:request.id(),token:token.id(),waking:waking.id(),armed:armed.id()};
        let tracked shared=AtomicInvariant::new(ids,Shared{request,token,waking,issued:Ghost(0),armed},0);
        (Rescan{requested,owner,shared:Tracked(shared)},Tracked(worker))
    }

    // One attempt to consume the park token. A real park blocks on false.
    // The ghost result is the state that a blocked worker observes.
    fn try_park(&self,Tracked(worker):Tracked<&mut GhostVar<bool>>)
        ->(out:(bool,Ghost<Shared>))
        requires self.wf(),old(worker).id()==self.shared@.constant().armed,old(worker)@,
        ensures final(worker).id()==old(worker).id(),
            final(worker)@==!out.0,Protocol::inv(self.shared@.constant(),out.1@),
            !out.0 && out.1@.request.value() ==> !out.1@.waking@.dom().is_empty(),
    {
        let returned;
        let ghost mut seen=arbitrary();
        open_atomic_invariant!(self.shared.borrow() => s => {
            proof {s.armed.agree(worker);seen=s;}
            returned=self.owner.swap(Tracked(&mut s.token),false);
            proof {if returned {s.armed.update(worker,false);}}
        });
        (returned,Ghost(seen))
    }
}

// The last publisher leaves either no request or a token behind.
proof fn settled(k:Ids,s:Shared)
    requires Protocol::inv(k,s),s.armed@,s.waking@.dom().is_empty(),
    ensures s.request.value() ==> s.token.value(),
{}
}
fn main(){}
