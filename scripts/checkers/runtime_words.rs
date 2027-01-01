//! Independent sequential checks on native integer and layout helpers.
#![allow(dead_code)]
use std::collections::{BTreeMap, BTreeSet};

#[path = "../../crates/ritsu/src/permit_steps.rs"]
mod credit;
#[path = "../../crates/ritsu/src/core/room/line.rs"]
mod seats;
#[path = "../../crates/verus-memory/src/storage.rs"]
mod storage;
#[path = "../../crates/ritsu/src/runtime/vacancy_ticket.rs"]
mod ticket;
#[path = "../../crates/ritsu/src/primitives/version_steps.rs"]
mod version;
#[macro_use]
#[path = "../../crates/ritsu/src/io/timer_steps.rs"]
mod timers;

macro_rules! items { ($($item:item)*) => { $($item)* }; }
timer_steps!(items);
include!("../../crates/verus-memory/src/packed_steps.rs");
include!("../../crates/verus-memory/src/word_steps.rs");

#[kani::proof]
#[kani::unwind(12)]
fn packed_tickets() {
    // Arbitrary bytes in all seven lanes, even the unused lanes. The metadata
    // satisfies the FIFO's precondition (0..=7, optionally marked closed).
    let len = kani::any_where(|n: &u8| *n <= 7);
    let mut bytes: [u8; 8] = kani::any();
    let closed: bool = kani::any();
    bytes[7] = len;
    let ticket = kani::any::<u8>();
    let open = u64::from_le_bytes(bytes);
    let word = if closed { close_word(open) } else { open };
    let mut pushed = bytes;
    if closed {
        pushed[7] |= 8;
    } else if len < 7 {
        pushed[len as usize] = ticket;
        pushed[7] += 1;
    }
    assert_eq!(
        send_byte(word, ticket).to_le_bytes(),
        pushed,
        "ticket byte and metadata"
    );
    let mut popped = pushed;
    if popped[7] & 7 != 0 {
        popped.copy_within(1..7, 0);
        popped[6] = 0;
        popped[7] -= 1;
    }
    assert_eq!(
        receive_byte(u64::from_le_bytes(pushed)).to_le_bytes(),
        popped
    );
}

#[kani::proof]
fn ticket_revision_and_stamp() {
    // Full words, including their final representable revisions; first ticket
    // registration excludes exhausted counters per its Verus precondition.
    let old: u64 = kani::any();
    let closed: bool = kani::any();
    let expected = old.checked_add(1);
    assert_eq!(new_stamp(old), expected, "timer stamp never repeats");
    let (revision, sealed, committed) = version::advance(old, closed);
    assert_eq!(committed, !closed && expected.is_some());
    assert_eq!(revision, if committed { expected.unwrap() } else { old });
    assert_eq!(
        sealed,
        closed || revision == u64::MAX,
        "last revision seals"
    );
    let mut seen = old;
    assert_eq!(
        version::observe(revision, sealed, &mut seen),
        if revision != old {
            Some(Some(revision))
        } else if sealed {
            Some(None)
        } else {
            None
        }
    );
    let stored: Option<u64> = kani::any();
    kani::assume(stored.is_some() || expected.is_some());
    let (mut next, mut key) = (old, stored);
    let id = ticket::assign(&mut next, &mut key);
    assert_eq!(Some(id), stored.or(expected), "vacancy ticket stays bound");
    assert_eq!(ticket::assign(&mut next, &mut key), id);
    assert_eq!(next, if stored.is_some() { old } else { id });
    assert_eq!(unregister(&mut key), Some(id));
    assert_eq!(unregister(&mut key), None);
}

#[kani::proof]
#[kani::unwind(20)]
fn seats_and_credits() {
    // Empty waiting line, so take/release can be checked over full machine
    // words without a wake or another owner. Waiter flag is symbolic for credit.
    let free: usize = kani::any();
    let count: usize = kani::any();
    let closed: bool = kani::any();
    let mut balance = free;
    let mut queue = BTreeMap::<u64, (usize, u8)>::new();
    let mut served = BTreeSet::new();
    assert_eq!(
        seats::take(&queue, closed, &mut balance, count),
        !closed && count <= free
    );
    if !closed && count <= free {
        assert!(seats::release(&mut queue, &mut served, &mut balance, count).is_empty());
    }
    assert_eq!(balance, free, "seat refund conserves capacity");

    let waiter: bool = kani::any();
    kani::assume(waiter || free < usize::MAX);
    let (balance, handoff) = credit::release_credit(free, waiter);
    assert_eq!(handoff, waiter);
    assert_eq!(
        balance as u128 + u128::from(handoff),
        free as u128 + 1,
        "credit conservation"
    );
}

#[kani::proof_for_contract(credit::release_credit)]
fn credit_contract() {
    credit::release_credit(kani::any(), kani::any());
}

#[kani::proof]
fn many_refunds() {
    // Base, exit and preservation of balance = target - left. Check one
    // native refund at any step of a representable history without waiters.
    let (start, returns): (usize, usize) = kani::any();
    let Some(target) = start.checked_add(returns) else {
        return;
    };
    assert_eq!(target - returns, start);
    let left = kani::any_where(|n: &usize| *n <= returns);
    let balance = target - left;
    if left == 0 {
        assert_eq!(balance, target);
    } else {
        let (after, handoff) = credit::release_credit(balance, false);
        assert!(
            !handoff && after == target - (left - 1),
            "refund step preserves the balance"
        );
    }
}

#[kani::proof]
#[kani::unwind(12)]
fn arena_layout() {
    // Two simultaneously live arenas, one slot in each, one reuse, two values.
    let (a, b): (u32, u32) = kani::any();
    let mut first = storage::Arena::new();
    let mut second = storage::Arena::new();
    assert!(first.is_empty());
    let stale = first.insert(a);
    let other = second.insert(b);
    assert!(first.get_mut(other).is_none());
    assert_eq!(first.remove(stale), Some(a));
    assert!(first.is_empty());
    let live = first.insert(a);
    assert!(
        first.get_mut(stale).is_none(),
        "stale generation cannot edit reused slot"
    );
    *first.get_mut(live).unwrap() = b;
    assert_eq!(first.remove(live), Some(b));
    assert_eq!(second.remove(other), Some(b));
}

// The proof harness supplies these modules at its root.
mod moving_core {
    pub(crate) use crate::*;
}
