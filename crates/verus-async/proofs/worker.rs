// Compose ownership transfer with the executable one-shot result protocol.
#![allow(dead_code)]
include!("stealing.rs");

mod result {
    include!("../../verus-memory/proofs/publication.rs");

    verus! {
        // Receiver withdrawal can precede publication, follow it, or never occur.
        pub fn resolve<T>(value: Option<T>, before: bool, after: bool) -> (out: Option<T>)
            ensures out == (if before || after { None } else { value }),
        {
            let mut slot = Slot::Empty;
            if before { let _ = close(&mut slot); }
            match value {
                Some(v) => {
                    let rejected = publish(&mut slot, v);
                    assert(rejected == (if before { Err(v) } else { Ok(()) }));
                }
                None => { let _ = close(&mut slot); }
            }
            if after { let _ = close(&mut slot); }
            let observed = take(&mut slot);
            assert(observed != Err(TryTakeError::Empty));
            let second = take(&mut slot);
            assert(second == Err(TryTakeError::Closed));
            match observed {
                Ok(v) => Some(v),
                Err(_) => None,
            }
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
// None from the final poll stands for a caught panic.
fn terminal<T>(
    Ghost(s): Ghost<Inbox>, Ghost(d): Ghost<Inbox>, Ghost(j): Ghost<Job>, Ghost(cap): Ghost<nat>,
    stolen: bool, shutdown: bool, cancelled: bool, poll: Option<T>,
    withdrawn_early: bool, withdrawn_late: bool,
) -> (out: (Ghost<Inbox>, Ghost<Inbox>, Option<T>))
    requires
        valid(s, cap), valid(d, cap), s.worker != d.worker,
        s.held.disjoint(d.held), s.queued.contains(j), !s.closed,
        stolen ==> eligible(s, d, j, cap),
    ensures ({
        let a = out.0@;
        let b = out.1@;
        &&& valid(a, cap) && valid(b, cap) && a.held.disjoint(b.held)
        &&& a.live + b.live + 1 == s.live + d.live
        &&& a.held == s.held.remove(j) && b.held == d.held
        &&& !a.held.contains(j) && !b.held.contains(j)
        &&& !a.queued.contains(j) && !b.queued.contains(j)
        &&& out.2 == (if shutdown || cancelled || withdrawn_early || withdrawn_late {
            None
        } else { poll })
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
    let value = if shutdown || cancelled { None } else { poll };
    let observed = result::resolve(value, withdrawn_early, withdrawn_late);
    (Ghost(a), Ghost(b), observed)
}

}
