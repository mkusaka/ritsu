//! Waiters that can lose one race to a newer caller, but never two.
//!
//! A selected waiter owns a retry, not the unit it was woken for. Running
//! callers may take that unit first, which avoids idling until the waiter is
//! polled. The waiter then becomes overdue. It keeps its place in the queue
//! and one unit is set aside for it until it completes or is dropped.
use crate::primitives::{RegisteredTickets, Ticket};
use std::{
    collections::{BTreeMap, BTreeSet},
    task::Waker,
};

mod reservation;

#[derive(Default)]
pub(super) struct FairQueue {
    waiting: RegisteredTickets,
    // Selection takes the smallest ticket, so every waiting ticket below an
    // overdue one is overdue as well.
    overdue: BTreeSet<Ticket>,
}

pub(super) struct Turn {
    pub(super) granted: bool,
    pub(super) retired: Option<Waker>,
}

impl FairQueue {
    /// Units a caller outside the queue may take.
    pub(super) fn unreserved(&self, available: usize) -> usize {
        reservation::unreserved(available, self.overdue.len())
    }

    fn admits(&self, ticket: Ticket, available: usize) -> bool {
        reservation::admits(available, self.overdue.range(..ticket).count())
    }

    // A new exclusive borrow proves that any older operation cannot
    // be polled again. A forgotten future may have left one registration.
    // Refresh that ticket in poll(), retiring the old waker after unlock.
    // An already selected observer is absent and cannot be reclaimed.
    pub(super) fn recover_exclusive(&self, ticket: &mut Option<Ticket>) {
        if ticket.is_none() {
            *ticket = self.waiting.first();
        }
    }

    // Only the exhausted path needs a non-mutating preview. A waiter
    // still present in the map must refresh its observer before sleeping.
    pub(super) fn grantable(&self, ticket: Option<Ticket>, available: usize, closed: bool) -> bool {
        match ticket {
            None => closed || self.unreserved(available) > 0,
            Some(id) => !self.waiting.contains(id) && (closed || self.admits(id, available)),
        }
    }

    pub(super) fn poll(
        &mut self,
        ticket: &mut Option<Ticket>,
        waker: Waker,
        available: usize,
        closed: bool,
    ) -> Turn {
        let mut turn = Turn {
            granted: false,
            retired: None,
        };
        let Some(id) = *ticket else {
            let ready = closed || self.unreserved(available) > 0;
            (turn.granted, turn.retired) = self.waiting.poll_retry(ticket, waker, ready);
            return turn;
        };
        if self.waiting.contains(id) {
            (_, turn.retired) = self.waiting.poll_retry(ticket, waker, false);
        } else if closed || self.admits(id, available) {
            reservation::release(&mut self.overdue, id);
            (turn.granted, turn.retired) = self.waiting.poll_retry(ticket, waker, true);
        } else {
            reservation::mark(&mut self.overdue, id);
            // The remaining units belong to older waiters, and enough of those are
            // awake. So nobody has to be woken. See proofs/fair_channel.rs.
            self.waiting.restore(id, waker);
        }
        turn
    }

    pub(super) fn select(&mut self) -> Option<Waker> {
        self.waiting.select().map(|(_, waker)| waker)
    }

    /// Remove a registration, if it is still waiting, and its reservation.
    pub(super) fn abandon(&mut self, ticket: &mut Option<Ticket>) -> (Option<Waker>, bool) {
        if let Some(id) = ticket {
            reservation::release(&mut self.overdue, *id);
        }
        self.waiting.abandon(ticket)
    }

    pub(super) fn batch(&mut self) -> BTreeMap<Ticket, Waker> {
        self.waiting.batch()
    }
}
