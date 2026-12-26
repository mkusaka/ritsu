// Compose ownership transfer with the executable remote result protocol.
#![allow(dead_code)]
include!("stealing.rs");

mod result {
    include!("remote.rs");

    verus! {
        // Exactly one of the caller and a disposal path receives the value.
        pub fn resolve<T>(value:T,before:bool,after:bool)->(out:(Option<T>,Option<T>))
            ensures out==if before || after {(None,Some(value))} else {(Some(value),None)},
        {
            let mut worker=Some(Some(2u8));
            let mut slot=Slot::<T,u8>::Waiting(Some(1));
            if before {
                let (cancel,prior)=withdraw_pair(&mut worker,&mut slot);
                assert(cancel==Some(2u8) && prior==Slot::<T,u8>::Waiting(Some(1u8)));
            }
            let (retire,published)=resolve_pair(&mut worker,&mut slot,value);
            assert(retire==if before {None} else {Some(2u8)});
            assert(published==if before {Err(value)} else {Ok(Some(1u8))});
            let rejected=match published {
                Err(v)=>Some(v),
                Ok(_)=>if after {
                    let (cancel,prior)=withdraw_pair(&mut worker,&mut slot);
                    assert(cancel.is_none());
                    match prior {
                        Slot::Finished(v)=>Some(v),
                        _=>None,
                    }
                } else {None},
            };
            let (first,_)=observe(&mut slot,None);
            let (second,_)=observe(&mut slot,None);
            assert(second==Slot::<T,u8>::Taken && worker.is_none());
            let observed=match first { Slot::Finished(v)=>Some(v), _=>None };
            (observed,rejected)
        }
    }
}

verus! {

// May be applied after arbitrary unrelated work on either worker, including
// closure. The caller supplies the *current* reservation sets.
proof fn discharge(owner: Inbox, peer: Inbox, j: Job, cap: nat)
    requires valid(owner, cap), valid(peer, cap), owner.held.disjoint(peer.held),
        owner.held.contains(j),
    ensures ({
        let next = remove(owner, j);
        &&& valid(next, cap) && next.held.disjoint(peer.held)
        &&& next.live + peer.live + 1 == owner.live + peer.live
        &&& next.held.union(peer.held) == owner.held.union(peer.held).remove(j)
        &&& !next.held.contains(j) && !peer.held.contains(j)
        &&& !eligible(next, peer, j, cap) && !eligible(peer, next, j, cap)
    }),
{
    release(owner, j, cap);
    assert(!peer.held.contains(j));
    assert(remove(owner, j).held.union(peer.held) =~= owner.held.union(peer.held).remove(j));
}

// One admitted job. Collapse Pending polls into stutters. A cancellation
// sampled before the final poll wins, one arriving inside Ready may lose.
// The runtime supplies the failure value. Keep E opaque so changes in
// error representation cannot affect receipt ownership.
fn terminal<T,E>(
    Ghost(s): Ghost<Inbox>, Ghost(d): Ghost<Inbox>, Ghost(j): Ghost<Job>, Ghost(cap): Ghost<nat>,
    stolen: bool, shutdown: bool, cancelled: bool, value: Result<T,E>,
    withdrawn_early: bool, withdrawn_late: bool,
) -> (out: (Ghost<Inbox>, Ghost<Inbox>, Option<Result<T,E>>, Option<Result<T,E>>))
    requires
        valid(s, cap), valid(d, cap), s.worker != d.worker,
        s.held.disjoint(d.held), s.queued.contains(j), !s.closed,
        stolen ==> eligible(s, d, j, cap),
        shutdown || cancelled ==> value.is_err(),
    ensures ({
        let a = out.0@;
        let b = out.1@;
        &&& valid(a, cap) && valid(b, cap) && a.held.disjoint(b.held)
        &&& a.live + b.live + 1 == s.live + d.live
        &&& a.held == s.held.remove(j) && b.held == d.held
        &&& !a.held.contains(j) && !b.held.contains(j)
        &&& !a.queued.contains(j) && !b.queued.contains(j)
        &&& out.2 == (if withdrawn_early || withdrawn_late {
            None
        } else { Some(value) })
        &&& out.3 == (if withdrawn_early || withdrawn_late {
            Some(value)
        } else { None })
    }),
{
    let ghost mut a = s;
    let ghost mut b = d;
    proof {
        if stolen {
            transfer(s, d, j, cap);
            a = remove(s, j);
            b = receive(d, j);
            if shutdown { b = Inbox { closed: true, ..b }; }
            assert(b.held.disjoint(a.held));
            discharge(b, a, j, cap);
            b = remove(b, j);
            assert(!d.held.contains(j));
            assert(b.held =~= d.held);
        } else {
            if shutdown {
                // Discard before first poll, without claiming for execution.
                a = Inbox { closed: true, ..s };
            } else {
                local_claim(s, j, cap);
                a = claim(s, j);
            }
            discharge(a, b, j, cap);
            a = remove(a, j);
        }
        assert(!a.held.contains(j) && !b.held.contains(j));
    }
    let (observed,rejected) = result::resolve(value, withdrawn_early, withdrawn_late);
    (Ghost(a), Ghost(b), observed, rejected)
}

}
