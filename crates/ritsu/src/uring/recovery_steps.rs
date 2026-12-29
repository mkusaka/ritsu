//! Disconnect only the reply. The owner keeps the descriptor and loan together
//! until a data receipt or an armed drain returns them.
use super::{claim_batch, observe_marker, retire_prefix};
use std::mem::ManuallyDrop;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Loan<F, B, R> {
    pub(super) data: ManuallyDrop<(F, B)>,
    pub(super) reply: Option<R>,
    pub(super) offset: u64,
    pub(super) write: bool,
    pub(super) token: u64,
}

#[cfg(verus_only)]
verus! {
pub(super) open spec fn detached<F,B,R>(v:Option<Loan<F,B,R>>) -> Option<Loan<F,B,R>> {
    match v {
        None => None,
        Some(x) => Some(Loan { reply: None, ..x }),
    }
}

// Observations of this iterator, not the entire kernel completion queue.
pub(super) uninterp spec fn tags<S>(s:S) -> Set<u64>;
pub(super) uninterp spec fn marker<S>(s:S) -> bool;

pub(super) open spec fn survivor<F,B,R>(v:Option<Loan<F,B,R>>, i:int, seen:Set<u64>) -> Option<Loan<F,B,R>> {
    if v.is_some() && v.unwrap().token as int % 256 == i && seen.contains(v.unwrap().token) {
        None
    } else { v }
}
}

#[cfg_attr(verus_only, verus_spec(
    requires forall|r:Option<R>| #[trigger] abandon.requires((r,)),
    ensures final(batch).len() == old(batch).len(),
        forall|j:int| 0 <= j < old(batch).len() ==>
            #[trigger] final(batch)@[j] == detached(old(batch)@[j]),
))]
pub(super) fn disconnect<F, B, R>(
    batch: &mut [Option<Loan<F, B, R>>],
    abandon: impl Fn(Option<R>),
) {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant i <= batch.len(), batch.len() == old(batch).len(),
            forall|r:Option<R>| #[trigger] abandon.requires((r,)),
            forall|j:int| 0 <= j < batch.len() ==> #[trigger] batch@[j] ==
                if j < i { detached(old(batch)@[j]) } else { old(batch)@[j] },
        decreases batch.len() - i,
    ))]
    while i < batch.len() {
        if let Some(entry) = &mut batch[i] {
            abandon(entry.reply.take());
        }
        i += 1;
    }
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Receipts: Sized {
    #[cfg_attr(verus_only, verus_spec(out =>
        ensures match out {
            Some((tag,rc)) => tags(*final(self)) == tags(*old(self)).insert(tag)
                && marker(*final(self)) == (marker(*old(self)) || (tag == u64::MAX && rc == 0)),
            None => tags(*final(self)) == tags(*old(self)) && marker(*final(self)) == marker(*old(self)),
        },
    ))]
    fn receipt(&mut self) -> Option<(u64, i32)>;
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == loan.token))]
fn token<F, B, R>(loan: &Loan<F, B, R>) -> u64 {
    loan.token
}

// Run data callbacks even after seeing the marker. Only missing receipts
// count as drained, and only after the entire visible window.
#[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
#[cfg_attr(verus_only, verus_spec(count =>
    requires tags(*old(events)).is_empty(), !marker(*old(events)),
        forall|j:int| 0 <= j < old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> old(slots)@[j].unwrap().token < u64::MAX,
        forall|x:Loan<F,B,R>, rc:i32| #[trigger] finish.requires((x,rc)),
        forall|x:Loan<F,B,R>| #[trigger] release.requires((x,)),
    ensures final(slots).len() == old(slots).len(),
        forall|j:int| 0 <= j < old(slots).len() ==> #[trigger] final(slots)@[j] ==
            if armed && marker(*final(events)) { None }
            else { survivor(old(slots)@[j], j, tags(*final(events))) },
        count == if armed && marker(*final(events)) {
            super::remaining(Seq::new(old(slots)@.len(), |j:int|
                survivor(old(slots)@[j], j, tags(*final(events)))), old(slots)@.len())
        } else { 0nat },
))]
pub(super) fn reap<F, B, R, S: Receipts>(
    slots: &mut [Option<Loan<F, B, R>>],
    armed: bool,
    events: &mut S,
    finish: impl Fn(Loan<F, B, R>, i32),
    release: impl Fn(Loan<F, B, R>),
) -> usize {
    let mut confirmed = false;
    #[cfg_attr(verus_only, verus_spec(invariant
        slots.len() == old(slots).len(), confirmed == (armed && marker(*events)),
        forall|j:int| 0 <= j < old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> old(slots)@[j].unwrap().token < u64::MAX,
        forall|j:int| 0 <= j < slots.len() ==> #[trigger] slots@[j] ==
            survivor(old(slots)@[j], j, tags(*events)),
        forall|x:Loan<F,B,R>, rc:i32| #[trigger] finish.requires((x,rc)),
        forall|x:Loan<F,B,R>| #[trigger] release.requires((x,)),
    ))]
    loop {
        #[cfg(verus_only)]
        proof_decl! { let ghost before = slots@; let ghost prior = tags(*events); }
        let Some((tag, rc)) = events.receipt() else {
            #[cfg(verus_only)]
            proof! {
                assert(slots@ =~= Seq::new(old(slots)@.len(), |j:int|
                    survivor(old(slots)@[j], j, tags(*events))));
            }
            return retire_prefix(slots, confirmed, release);
        };
        if !observe_marker(&mut confirmed, armed, tag, rc) {
            let claimed = claim_batch(slots, tag, token);
            #[cfg(verus_only)]
            proof! {
                let i = tag as int % 256;
                let hit = i < before.len() && before[i].is_some() && before[i].unwrap().token == tag;
                assert(claimed == if hit { before[i] } else { None });
                assert(slots@ =~= if hit { before.update(i,None) } else { before });
            }
            if let Some(flight) = claimed {
                finish(flight, rc);
            }
        }
        #[cfg(verus_only)]
        proof! {
            assert forall|j:int| 0 <= j < slots.len() implies #[trigger] slots@[j] ==
                survivor(old(slots)@[j], j, tags(*events)) by {
                let original = old(slots)@[j];
                assert(before[j] == survivor(original, j, prior));
                if original.is_some() && original.unwrap().token == tag {
                    assert(tag < u64::MAX);
                }
            }
        }
    }
}
