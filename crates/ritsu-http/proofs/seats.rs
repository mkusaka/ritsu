//! Every admitted place of a listening server is counted, never above a limit,
//! and given back exactly once. A refused connection changes nothing.
//!
//! Not proved here, and assumed:
//! * The release of a socket runs once, after the last owner of its registration
//!   (the stream wherever it moved, and the task) is gone, also after a panic, a
//!   cancellation or a hand-over to a WebSocket. This is Rust ownership of an
//!   `Arc`. scripts/http-links.py pins who holds it; the tests
//!   `every_exit_of_a_connection_frees_the_count_of_its_address` and
//!   `a_handed_out_websocket_holds_its_place_until_it_is_dropped` run it.
//! * The locks serialize the steps, the semaphore keeps the seats within
//!   `max_connections` (crates/ritsu/proofs/permits.rs), and the atomic adds the
//!   value it is given.
#![feature(proc_macro_hygiene)]
#[path = "../src/capacity_steps.rs"]
mod capacity;
#[path = "../src/seat_steps.rs"]
mod steps;
use capacity::*;
use steps::*;
use vstd::prelude::*;
fn main() {}

verus! {
// One serial for each admitted socket that has not given its place back.
struct Ledger {
    next: nat,
    live: Set<nat>,
}

impl Ledger {
    spec fn fresh(self) -> bool {
        forall|id:nat| self.live.contains(id) ==> id < self.next
    }

    spec fn issue(self) -> Ledger {
        Ledger { next: self.next + 1, live: self.live.insert(self.next) }
    }

    spec fn retire(self, id: nat) -> Ledger {
        Ledger { next: self.next, live: self.live.remove(id) }
    }
}

// The sockets of one address: its count is its live serials and stays within
// its limit, and its permits are among the seats beside those of `others`.
spec fn valid<C>(c: C, limit: usize, seats: nat, l: Ledger, others: nat) -> bool {
    &&& l.fresh()
    &&& l.live.len() == count(c) <= limit
    &&& seats == l.live.len() + others
}

proof fn empty<C>(c: C, limit: usize, others: nat)
    requires count(c) == 0,
    ensures valid(c, limit, others, Ledger { next: 0, live: Set::empty() }, others),
{}

// Addresses::join, then Admission::admit.
fn admit<C: Counter, P, R>(c: &mut C, limit: usize, seats: &mut Vec<P>, permit: P, release: R,
    Ghost(l): Ghost<Ledger>, Ghost(others): Ghost<nat>) -> (out: Option<R>)
    requires valid(*old(c), limit, old(seats)@.len(), l, others),
    ensures
        out.is_some() == (count(*old(c)) < limit),
        out.is_some() ==> valid(*final(c), limit, final(seats)@.len(), l.issue(), others)
            && !l.live.contains(l.next),
        out.is_none() ==> count(*final(c)) == count(*old(c)) && final(seats)@ == old(seats)@,
{
    let none = || -> (t: Option<()>) ensures t.is_none() { None };
    let place = match reserve(c, limit, none) {
        Reservation::Fresh => Some(release),
        _ => None,
    };
    let out = seat(seats, permit, place);
    proof { assert(!l.live.contains(l.next)); }
    out
}

// The release of a socket of a limited address. It needs a live serial, which it
// retires, so no socket can give its place back a second time.
fn give_back<C: Counter, P>(c: &mut C, seats: &mut Vec<P>, Ghost(limit): Ghost<usize>,
    Ghost(l): Ghost<Ledger>, Ghost(id): Ghost<nat>, Ghost(others): Ghost<nat>) -> (gone: bool)
    requires valid(*old(c), limit, old(seats)@.len(), l, others), l.live.contains(id),
    ensures
        valid(*final(c), limit, final(seats)@.len(), l.retire(id), others),
        !l.retire(id).live.contains(id),
        count(*final(c)) + 1 == count(*old(c)),
        final(seats)@.len() + 1 == old(seats)@.len(),
        gone == (count(*final(c)) == 0),
        gone ==> l.live == set![id],
{
    proof { assert(l.live.len() > 0); }
    release(c);
    let permit = unseat(seats);
    let gone = vacant(c.read());
    proof {
        if gone {
            assert(l.retire(id).live =~= Set::<nat>::empty());
            assert(l.live =~= set![id]);
        }
    }
    gone
}

// Without a limit for each address every socket is admitted with the permit that
// the semaphore gave, and the seats alone are the count.
fn admit_any<P, R>(seats: &mut Vec<P>, permit: P, release: R, Ghost(l): Ghost<Ledger>)
    -> (out: Option<R>)
    requires l.fresh(), l.live.len() == old(seats)@.len(),
    ensures out == Some(release), l.issue().fresh(), l.issue().live.len() == final(seats)@.len(),
        !l.live.contains(l.next),
{
    proof { assert(!l.live.contains(l.next)); }
    seat(seats, permit, Some(release))
}

fn give_back_any<P>(seats: &mut Vec<P>, Ghost(l): Ghost<Ledger>, Ghost(id): Ghost<nat>)
    requires l.fresh(), l.live.len() == old(seats)@.len(), l.live.contains(id),
    ensures l.retire(id).fresh(), l.retire(id).live.len() == final(seats)@.len(),
        !l.retire(id).live.contains(id),
{
    proof { assert(l.live.len() > 0); }
    let permit = unseat(seats);
}

fn refused(total: u64) -> (after: u64)
    requires total < u64::MAX,
    ensures after == total + 1,
{
    total + refusal()
}
}
