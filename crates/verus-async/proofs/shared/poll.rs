//! Evidence at one return, not a cached observation of the next poll.
use vstd::prelude::*;

verus! {
pub enum Outcome { Empty, Input, Unknown }
pub enum Reason { Waiting, Interrupted }
pub enum Sample<W> {
    ConfirmedEmpty, Input, Failed,
    // The current observer is stored or a wake for it is already committed.
    Pending(Reason, Option<W>),
}
pub enum Use { Retry, Reuse, Idle, End }

pub open spec fn checked<W>(current:W, sample:Sample<W>, report:Outcome) -> bool {
    match sample {
        Sample::ConfirmedEmpty => report == Outcome::Empty,
        Sample::Input => report == Outcome::Input,
        Sample::Failed => report == Outcome::Unknown,
        Sample::Pending(_,registered) => registered == Some(current) && report == Outcome::Unknown,
    }
}

// Necessary evidence only. A protocol may need more than a fresh empty read.
pub open spec fn permits(report:Outcome, action:Use) -> bool {
    action == Use::Retry || report == Outcome::Empty
}

pub proof fn safety<W>(current:W, sample:Sample<W>, report:Outcome, action:Use)
    requires checked(current,sample,report),
    ensures report == Outcome::Unknown ==> (permits(report,action) == (action == Use::Retry)),
        permits(report,action) && action != Use::Retry ==> sample == Sample::<W>::ConfirmedEmpty,
        sample is Pending ==> report == Outcome::Unknown && sample->Pending_1 == Some(current),
{}

// Project each distinct loan, reserved permit or descriptor registration by
// identity. Some(value) names its owner-visible receipt, not just a count.
pub open spec fn returned<T>(held:Option<T>, receipt:Option<T>, retained:Option<T>) -> bool {
    receipt == held && retained.is_none()
}

pub proof fn drop_all<K,T>(held:Map<K,T>, receipts:Map<K,T>, retained:Map<K,T>)
    requires forall|k:K| #[trigger] returned(held.get(k), receipts.get(k), retained.get(k)),
    ensures receipts == held, retained == Map::<K,T>::empty(),
{
    assert forall|k:K| #![trigger receipts.contains_key(k)] #![trigger retained.contains_key(k)]
        receipts.contains_key(k) == held.contains_key(k)
        && (held.contains_key(k) ==> receipts[k] == held[k]) && !retained.contains_key(k) by {
        assert(returned(held.get(k),receipts.get(k),retained.get(k)));
    }
    assert(receipts =~= held);
    assert(retained =~= Map::<K,T>::empty());
}
}
