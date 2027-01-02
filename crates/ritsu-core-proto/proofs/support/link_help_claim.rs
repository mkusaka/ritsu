//! Dispatch after a Duty choice, and the local-work/retirement cancellation cut.
//! The choice is not tied to a victim. Ring polarity comes from the seat token.
use vstd::prelude::*;
fn main() {}

verus! {

struct Attend;
struct Wake(usize);
struct Me;
struct Marks { searching: bool, offered: bool }
impl Marks {
    fn is_searching(&self, _: &mut Me) -> (out: bool)
        ensures out == self.searching,
    { self.searching }

    fn clear_searching(&mut self, _: &mut Me)
        ensures !final(self).searching, final(self).offered == old(self).offered,
    { self.searching = false; }
}

struct Duty { marks: Marks, selected: Option<usize>, owed_ring: bool }
impl Duty {
    // `watch.rs` establishes the owed token request on Some. Caller arbitration
    // and competing offers do not make this result specific to one queue.
    fn call(&self, need: &mut Option<Attend>) -> (out: Option<Wake>)
        ensures *final(need) is None,
            match out { Some(w) => self.selected == Some(w.0), None => self.selected is None },
    {
        *need = None;
        match self.selected { Some(w) => Some(Wake(w)), None => None }
    }

    // The iRC11 core_token premise: only the setter replacing PARKED owes a
    // physical ring; other token requests still make the wake visible.
    fn wake(&self, call: Wake) -> (out: Option<usize>)
        ensures out == if self.owed_ring { Some(call.0) } else { None },
    { if self.owed_ring { Some(call.0) } else { None } }

    fn found(&mut self, me: &mut Me)
        ensures !final(self).marks.searching,
            final(self).marks.offered == old(self).marks.offered,
    /* FOUND */
}

struct Driver { duty: Duty }
struct Shared { driver: Driver, rung: Option<usize> }
impl Shared {
    fn ring(&mut self, seat: usize)
        ensures final(self).rung == Some(seat), final(self).driver == old(self).driver,
    { self.rung = Some(seat); }

    fn wake(&mut self, call: Wake)
        ensures final(self).driver == old(self).driver,
            final(self).rung == if old(self).driver.duty.owed_ring { Some(call.0) } else { old(self).rung },
    /* WAKE */

    fn call(&mut self, mut need: Option<Attend>)
        ensures final(self).driver == old(self).driver,
            final(self).rung == if need is Some && old(self).driver.duty.owed_ring
                && old(self).driver.duty.selected is Some { old(self).driver.duty.selected } else { old(self).rung },
    /* CALL */
}

}
