//! Work and accepted allowance for one completed TLS record.
use vstd::prelude::*;
fn main() {}

verus! {
const TURN: usize = /* TURN */;
const ALLOWED: usize = /* ALLOWED */;
const RECORD: usize = /* RECORD */;
const EARN: usize = /* EARN */;
struct Meter { work: usize, spent: usize, seen: usize, size: usize }
impl Meter {
    fn data(&mut self, count: usize)
        ensures final(self).spent == if count <= old(self).spent { old(self).spent-count } else { 0 },
            final(self).work == old(self).work,
    /* DATA */

    fn quiet(&mut self, size: usize) -> (out: bool)
        requires size <= 65540, old(self).work <= TURN + RECORD, old(self).spent <= EARN * ALLOWED,
        ensures final(self).work == old(self).work + size,
            final(self).spent == old(self).spent + EARN * (RECORD + size),
            out == (final(self).spent <= EARN * ALLOWED),
    /* QUIET */

    fn is_tired(&self) -> (out: bool) ensures out == (self.work >= TURN),
    /* TIRED */

    fn rest(&mut self) -> (out: bool)
        ensures out == (old(self).work >= TURN), final(self).spent == old(self).spent,
            final(self).work == if out { 0usize } else { old(self).work },
    /* REST */

    fn complete(&mut self) -> (out: Option<usize>)
        requires old(self).work < TURN,
        ensures final(self).work == old(self).work + RECORD, final(self).seen == 0,
            final(self).spent == old(self).spent, out == Some(old(self).size),
    { /* COMPLETE */ }
}

// `gained` is the newly available plaintext on the same locked connection.
// Success under this meter does not authorize an earlier rejected record.
fn charged(meter: &mut Meter, gained: usize, size: usize, established: bool, empty: usize) -> (ok: bool)
    requires size <= 65540, old(meter).work <= TURN + RECORD, old(meter).spent <= EARN * ALLOWED,
    ensures ok ==> final(meter).spent <= EARN * ALLOWED,
        gained > 0 ==> ok && final(meter).spent <= old(meter).spent && final(meter).work == old(meter).work,
        gained == 0 && established && size > empty ==>
            ok == (old(meter).spent + EARN * (RECORD + size) <= EARN * ALLOWED),
        gained == 0 && (!established || size <= empty) ==> ok && final(meter).spent == old(meter).spent,
{
    /* CHARGE */
    true
}
}
