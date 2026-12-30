//! Induction over completed ledger operations for one budget. The counters
//! describe this budget's contributions above the base, not atomic loads.
use super::ledger::{self, Amount, Counter, net};
use super::settlement;
use std::collections::VecDeque;
use vstd::prelude::*;
use vstd::resource::map::{GhostMapAuth, GhostPointsTo};

verus! {
type Slots = Map<nat, Amount>;
type Ticket = GhostPointsTo<nat, Amount>;
struct Held {
    amount: Amount,
    ticket: Tracked<Ticket>,
}
struct Owners<C> {
    server: C,
    used: C,
    queued: C,
    live: Tracked<GhostMapAuth<nat, Amount>>,
    next: Ghost<nat>,
}

spec fn bytes(m: Slots, i: nat, output: bool) -> nat {
    if m.contains_key(i) && (!output || m[i].output) { m[i].n as nat } else { 0 }
}
spec fn sum(m: Slots, end: nat, output: bool) -> nat
    decreases end,
{
    if end == 0 { 0 } else {
        let i = (end - 1) as nat;
        sum(m, i, output) + bytes(m, i, output)
    }
}
proof fn change(m: Slots, r: Slots, end: nat, i: nat, output: bool)
    requires i < end, forall|j: nat| j != i ==> #[trigger] bytes(r,j,output) == bytes(m,j,output),
    ensures sum(r,end,output) + bytes(m,i,output) == sum(m,end,output) + bytes(r,i,output),
        bytes(m,i,output) <= sum(m,end,output),
    decreases end,
{
    let k = (end - 1) as nat;
    if i < k { change(m,r,k,i,output); }
    else {
        assert forall|j: nat| j < k implies #[trigger] bytes(r,j,output) == bytes(m,j,output) by {}
        prefix(m,r,k,output);
    }
}
proof fn prefix(m: Slots, r: Slots, end: nat, output: bool)
    requires forall|j: nat| j < end ==> #[trigger] bytes(r,j,output) == bytes(m,j,output),
    ensures sum(m,end,output) == sum(r,end,output),
    decreases end,
{
    if end > 0 { prefix(m,r,(end - 1) as nat,output); }
}

impl<C: Counter> Owners<C> {
    spec fn inv(&self) -> bool {
        &&& forall|i: nat| self.live@@.contains_key(i) ==> i < self.next@
        &&& net(self.server) == sum(self.live@@,self.next@,false) == net(self.used)
        &&& net(self.queued) == sum(self.live@@,self.next@,true)
    }
    spec fn owns(&self, h: Held) -> bool {
        h.ticket@.id() == self.live@.id() && h.ticket@.value() == h.amount
    }
    fn empty(server: C, used: C, queued: C) -> (r: Self)
        requires net(server) == 0, net(used) == 0, net(queued) == 0,
        ensures r.inv(), r.next@ == 0, r.live@@ == Map::<nat,Amount>::empty(),
    {
        let tracked (live,_) = GhostMapAuth::new(Map::empty());
        Self { server, used, queued, live: Tracked(live), next: Ghost(0nat) }
    }
    fn claim(&mut self, limit: usize, n: usize, output: bool) -> (r: Option<Held>)
        requires old(self).inv(),
        ensures final(self).inv(), final(self).live@.id() == old(self).live@.id(),
            match r {
                Some(h) => final(self).owns(h) && h.amount == (Amount { n, output })
                    && h.ticket@.key() == old(self).next@ && final(self).next@ == old(self).next@ + 1
                    && final(self).live@@ == old(self).live@@.insert(old(self).next@,h.amount),
                None => final(self).next@ == old(self).next@ && final(self).live@@ == old(self).live@@,
            },
    {
        let Ok(amount) = ledger::reserve(&mut self.server,&mut self.used,&mut self.queued,limit,n,output)
            else { return None };
        let ghost i = self.next@;
        let tracked ticket;
        proof {
            ticket = self.live.borrow_mut().insert(i,amount);
            prefix(old(self).live@@,self.live@@,i,false);
            prefix(old(self).live@@,self.live@@,i,true);
            self.next = Ghost(i + 1);
        }
        Some(Held { amount, ticket: Tracked(ticket) })
    }
    // None ends ownership; Some(0) keeps a live zero-sized slot.
    fn settle(&mut self, h: Held, keep: Option<usize>) -> (r: Option<Held>)
        requires old(self).inv(), old(self).owns(h), keep.is_some() ==> keep.unwrap() <= h.amount.n,
        ensures final(self).inv(), final(self).live@.id() == old(self).live@.id(),
            final(self).next@ == old(self).next@, r.is_some() == keep.is_some(),
            match r {
                Some(t) => final(self).owns(t) && t.ticket@.key() == h.ticket@.key()
                    && t.amount.n == keep.unwrap() && t.amount.output == h.amount.output
                    && final(self).live@@ == old(self).live@@.insert(h.ticket@.key(),t.amount),
                None => final(self).live@@ == old(self).live@@.remove(h.ticket@.key()),
            },
    {
        let Held { mut amount, ticket: Tracked(ticket) } = h;
        let ghost i = ticket.key();
        proof {
            ticket.agree(self.live.borrow());
            self.live.borrow_mut().delete_points_to(ticket);
            change(old(self).live@@,self.live@@,self.next@,i,false);
            change(old(self).live@@,self.live@@,self.next@,i,true);
        }
        if let Some(n) = keep {
            ledger::shrink(&mut self.server,&mut self.used,&mut self.queued,&mut amount,n);
            let tracked renewed;
            proof {
                renewed = self.live.borrow_mut().insert(i,amount);
                assert(self.live@@ =~= old(self).live@@.insert(i,amount));
                change(old(self).live@@,self.live@@,self.next@,i,false);
                change(old(self).live@@,self.live@@,self.next@,i,true);
            }
            Some(Held { amount, ticket: Tracked(renewed) })
        } else {
            settlement::refund(&mut self.server,&mut self.used,&mut self.queued,&mut amount);
            None
        }
    }
    fn page(&mut self, h: Held, buf: &mut Vec<u8>, replacement: Vec<u8>, len: usize, start: usize)
        requires old(self).inv(), old(self).owns(h), start <= len <= old(buf).len(), len <= u32::MAX,
        ensures final(self).inv(), final(self).live@.id() == old(self).live@.id(),
            final(self).next@ == old(self).next@,
            final(self).live@@ == old(self).live@@.remove(h.ticket@.key()),
    {
        let mut pages = VecDeque::new();
        ledger::install(&mut pages,buf,replacement,len,h);
        let mut offset = start;
        let mut through = start as u32;
        let (_,owner,_,_) = ledger::take(&mut pages,&mut offset,&mut through,false).unwrap();
        assert(owner.ticket@.key() == h.ticket@.key() && pages@.len() == 0);
        self.settle(owner,None);
    }
}
}
