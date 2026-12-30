//! Positive changes are serialized by the idle map. A concurrent close
//! can only lower the observed upper bound before the increment.
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg(verus_only)]
verus! {
pub(super) uninterp spec fn count<C>(c: C) -> nat;
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Counter: Sized {
    #[cfg_attr(verus_only, verus_spec(n => ensures n == count(*self)))]
    fn read(&self) -> usize;

    #[cfg_attr(verus_only, verus_spec(
        requires count(*old(self)) < usize::MAX,
        ensures count(*final(self)) == count(*old(self)) + 1,
    ))]
    fn increment(&mut self);

    #[cfg_attr(verus_only, verus_spec(
        requires count(*old(self)) > 0,
        ensures count(*final(self)) + 1 == count(*old(self)),
    ))]
    fn decrement(&mut self);
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Reservation<T> {
    Fresh,
    Transfer(T),
    Wait,
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires count(*old(counter)) <= limit, victim.requires(()),
    ensures
        count(*final(counter)) <= limit,
        match out {
            Reservation::Fresh => count(*old(counter)) < limit
                && count(*final(counter)) == count(*old(counter)) + 1,
            Reservation::Transfer(t) => count(*old(counter)) == limit
                && count(*final(counter)) == limit && victim.ensures((), Some(t)),
            Reservation::Wait => count(*old(counter)) == limit
                && count(*final(counter)) == limit && victim.ensures((), None),
        },
))]
pub(super) fn reserve<C: Counter, T>(
    counter: &mut C,
    limit: usize,
    victim: impl FnOnce() -> Option<T>,
) -> Reservation<T> {
    if counter.read() < limit {
        counter.increment();
        Reservation::Fresh
    } else if let Some(item) = victim() {
        Reservation::Transfer(item)
    } else {
        Reservation::Wait
    }
}

// The map itself owns one reference.
#[cfg_attr(verus_only, verus_spec(out => ensures out == (owners > 1)))]
pub(crate) fn keep_account(owners: usize) -> bool {
    owners > 1
}

// After victim destruction, only a global transfer displaces an origin charge.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures match replacement {
        Some(p) => *final(origin) == p && out == Some(*old(origin)),
        None => *final(origin) == *old(origin) && out.is_none(),
    },
))]
pub(super) fn rebind<P>(origin: &mut P, replacement: Option<P>) -> Option<P> {
    match replacement {
        Some(mut place) => {
            std::mem::swap(origin, &mut place);
            Some(place)
        }
        None => None,
    }
}

// Keep the provisional guard alive even while selecting a global victim.
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Opening<T, P> {
    Same(T),
    New(P),
    Replace(T, P),
    Refund(P),
    Blocked,
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires count(*old(total)) <= limit, place.requires(()), victim.requires(()),
    ensures count(*final(total)) <= limit,
        count(*final(total)) == count(*old(total)) + if out is New { 1int } else { 0int },
        match out {
            Opening::Same(t) => first == Reservation::Transfer(t),
            Opening::Blocked => first == Reservation::<T>::Wait,
            Opening::New(p) => first is Fresh && place.ensures((), p) && count(*old(total)) < limit,
            Opening::Replace(t,p) => first is Fresh && place.ensures((), p)
                && count(*old(total)) == limit && victim.ensures((), Some(t)),
            Opening::Refund(p) => first is Fresh && place.ensures((), p)
                && count(*old(total)) == limit && victim.ensures((), None),
        },
))]
pub(super) fn complete<C: Counter, T, P>(
    first: Reservation<T>,
    place: impl FnOnce() -> P,
    total: &mut C,
    limit: usize,
    victim: impl FnOnce() -> Option<T>,
) -> Opening<T, P> {
    let guard = match first {
        Reservation::Transfer(t) => return Opening::Same(t),
        Reservation::Wait => return Opening::Blocked,
        Reservation::Fresh => place(),
    };
    match reserve(total, limit, victim) {
        Reservation::Fresh => Opening::New(guard),
        Reservation::Transfer(t) => Opening::Replace(t, guard),
        Reservation::Wait => Opening::Refund(guard),
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out.is_some() == (old(queue)@.len() > 0),
        out.is_some() ==> old(queue)@ == seq![out.unwrap()] + final(queue)@,
        out.is_none() ==> old(queue)@ == final(queue)@,
))]
pub(crate) fn evict<T>(queue: &mut std::collections::VecDeque<T>) -> Option<T> {
    let item = queue.pop_front();
    #[cfg(verus_only)]
    proof! {
        if item.is_some() {
            assert(old(queue)@ =~= seq![item.unwrap()] + queue@);
        }
    }
    item
}

#[cfg_attr(verus_only, verus_spec(
    requires count(*old(counter)) > 0,
    ensures count(*final(counter)) + 1 == count(*old(counter)),
))]
pub(super) fn release<C: Counter>(counter: &mut C) {
    counter.decrement();
}
