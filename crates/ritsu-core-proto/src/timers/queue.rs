//! Transitions under one store lock. The caller owns the detached wakers.
use super::{deadline::publish, first_entry, head, Instant, Key, Publication};
#[cfg(verus_only)]
use super::{extend, minimum, prefix};
use std::collections::BTreeMap;
#[cfg(verus_only)]
use vstd::{prelude::*, std_specs::btree::*};

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(map)),
    ensures btree_map_wf(final(map)), match out {
        Some(w) => exists|k: Key| #[trigger] minimum(old(map)@, k) && k.0 <= now
            && w == old(map)@[k] && final(map)@ == old(map)@.remove(k),
        None => final(map)@ == old(map)@ &&
            forall|k: Key| #[trigger] old(map)@.contains_key(k) ==> k.0 > now,
    },
))]
fn pop_due<W>(map: &mut BTreeMap<Key, W>, now: Instant) -> Option<W> {
    let entry = first_entry(map)?;
    if entry.key().0 > now {
        return None;
    }
    Some(entry.remove())
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Waiting<U, W> {
    pub(super) timers: BTreeMap<Key, W>,
    pub(super) last: u64,
    pub(super) one: Option<U>,
}

#[cfg_attr(verus_only, verus_verify)]
impl<U, W> Waiting<U, W> {
    #[cfg_attr(verus_only, verus_spec(out =>
        ensures out.valid(), out.last == 0, out.timers@ == Map::<Key, W>::empty(),
    ))]
    pub(super) fn new() -> Self {
        Self {
            timers: BTreeMap::new(),
            last: 0,
            one: None,
        }
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), old(self).last < u64::MAX, take.requires(()),
            old(p).valid(),
        ensures final(self).valid(), final(self).last == old(self).last + 1,
            out.0 == (due, final(self).last), !old(self).timers@.contains_key(out.0),
            final(self).timers@ == old(self).timers@.insert(out.0, waker),
            final(self).timers@.dom().len() == old(self).timers@.dom().len() + 1,
            out.1 == minimum(final(self).timers@, out.0),
            final(p).published(old(p), final(self).timers@), final(self).one.is_some(),
            if old(self).one.is_none() { take.ensures((), final(self).one.unwrap()) }
            else { final(self).one == old(self).one },
    ))]
    pub(super) fn add(
        &mut self,
        due: Instant,
        waker: W,
        take: impl FnOnce() -> U,
        p: &mut Publication<'_>,
    ) -> (Key, bool) {
        self.last += 1;
        let key = (due, self.last);
        if self.one.is_none() {
            self.one = Some(take());
        }
        self.timers.insert(key, waker);
        let first = head(&self.timers);
        #[cfg(verus_only)]
        proof! {
            assert(self.timers@.dom() =~= old(self).timers@.dom().insert(key));
            assert(self.timers@.contains_key(key));
            assert(minimum(self.timers@, first.unwrap()));
            if minimum(self.timers@, key) { assert(key == first.unwrap()); }
        }
        let first = first.expect("just inserted a timer");
        publish(p, Some(first.0));
        (key, first == key)
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.valid(), forall|w: &W| #[trigger] same.requires((w,)),
        ensures out.is_some() == self.timers@.contains_key(key),
            out.is_some() ==> same.ensures((&self.timers@[key],), out.unwrap()),
    ))]
    pub(super) fn observer(&self, key: Key, same: impl FnOnce(&W) -> bool) -> Option<bool> {
        let present = self.timers.get(&key)?;
        Some(same(present))
    }

    /// The new waker was cloned without the lock. Search again under the lock.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(),
        ensures final(self).valid(), final(self).last == old(self).last,
            final(self).one == old(self).one, out == old(self).timers@.contains_key(key),
            if out {
                final(self).timers@ == old(self).timers@.insert(key, *old(new)) &&
                *final(new) == old(self).timers@[key]
            } else { final(self).timers@ == old(self).timers@ && *final(new) == *old(new) },
    ))]
    pub(super) fn renew(&mut self, key: Key, new: &mut W) -> bool {
        if let Some(slot) = self.timers.get_mut(&key) {
            std::mem::swap(slot, new);
            true
        } else {
            false
        }
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires btree_map_wf(&old(self).timers), old(p).valid(),
        ensures final(self).timers == old(self).timers, final(self).last == old(self).last,
            final(p).published(old(p), final(self).timers@),
            if final(self).timers@.dom().is_empty() { final(self).one.is_none() && out == old(self).one }
            else { final(self).one == old(self).one && out.is_none() },
    ))]
    fn finish(&mut self, p: &mut Publication<'_>) -> Option<U> {
        let first = head(&self.timers);
        match first {
            Some(k) => {
                publish(p, Some(k.0));
                None
            }
            None => {
                publish(p, None);
                self.one.take()
            }
        }
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), old(p).valid(),
        ensures final(self).released(old(self), out.1), final(p).published(old(p), final(self).timers@),
            final(self).timers@ == old(self).timers@.remove(key),
            out.0 == if old(self).timers@.contains_key(key) { Some(old(self).timers@[key]) } else { None },
            final(self).timers@.dom().len() + (if out.0.is_some() { 1nat } else { 0nat })
                == old(self).timers@.dom().len(),
    ))]
    pub(super) fn cancel(&mut self, key: Key, p: &mut Publication<'_>) -> (Option<W>, Option<U>) {
        let removed = self.timers.remove(&key);
        #[cfg(verus_only)]
        proof! { assert(self.timers@.dom() =~= old(self).timers@.dom().remove(key)); }
        (removed, self.finish(p))
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), old(p).valid(),
        ensures final(self).released(old(self), out), final(p).published(old(p), final(self).timers@),
            forall|k: Key| #[trigger] final(self).timers@.contains_key(k) <==>
                old(self).timers@.contains_key(k) && k.0 > now,
            exists|keys: Seq<Key>| prefix(old(self).timers@, final(self).timers@, keys, now, old(batch)@, final(batch)@),
    ))]
    pub(super) fn fire(
        &mut self,
        now: Instant,
        batch: &mut Vec<W>,
        p: &mut Publication<'_>,
    ) -> Option<U> {
        self.fire_prefix(now, batch, p, 0)
    }

    /// A zero limit is the full cut. A bounded cut republishes the remainder, even if due.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), old(p).valid(),
        ensures final(self).released(old(self), out), final(p).published(old(p), final(self).timers@),
            limit > 0 ==> final(batch)@.len() <= old(batch)@.len() + limit,
            (limit == 0 || final(batch)@.len() < old(batch)@.len() + limit) ==>
                (forall|k: Key| #[trigger] final(self).timers@.contains_key(k) <==>
                    old(self).timers@.contains_key(k) && k.0 > now),
            exists|keys: Seq<Key>| prefix(old(self).timers@, final(self).timers@, keys, now, old(batch)@, final(batch)@),
    ))]
    pub(super) fn fire_prefix(
        &mut self,
        now: Instant,
        batch: &mut Vec<W>,
        p: &mut Publication<'_>,
        limit: usize,
    ) -> Option<U> {
        let start = batch.len();
        #[cfg(verus_only)]
        proof_decl! { let ghost mut keys = Seq::<Key>::empty(); }
        #[cfg(verus_only)]
        proof! { assert(batch@.take(batch@.len() as int) =~= batch@); }
        #[cfg_attr(verus_only, verus_spec(
            invariant btree_map_wf(&self.timers), self.one == old(self).one, self.last == old(self).last,
                prefix(old(self).timers@, self.timers@, keys, now, old(batch)@, batch@),
                start == old(batch)@.len(), limit > 0 ==> keys.len() <= limit,
            ensures btree_map_wf(&self.timers), self.one == old(self).one, self.last == old(self).last,
                prefix(old(self).timers@, self.timers@, keys, now, old(batch)@, batch@),
                limit > 0 ==> keys.len() <= limit,
                (limit == 0 || keys.len() < limit) ==>
                    (forall|k: Key| #[trigger] self.timers@.contains_key(k) ==> k.0 > now),
            decreases self.timers@.dom().len(),
        ))]
        loop {
            if limit != 0 && batch.len() - start == limit {
                break;
            }
            #[cfg(verus_only)]
            proof_decl! { let ghost prior = self.timers@; }
            let Some(waker) = pop_due(&mut self.timers, now) else {
                break;
            };
            #[cfg(verus_only)]
            proof! {
                let k = choose|k: Key| #[trigger] minimum(prior, k) && k.0 <= now
                    && waker == prior[k] && self.timers@ == prior.remove(k);
                extend(old(self).timers@, prior, keys, now, old(batch)@, batch@, k);
                keys = keys.push(k);
            }
            batch.push(waker);
        }
        #[cfg(verus_only)]
        proof! {
            assert forall|k: Key| old(self).timers@.contains_key(k) && k.0 > now implies
                #[trigger] self.timers@.contains_key(k) by {
                if keys.contains(k) {
                    let i = choose|i: int| 0 <= i < keys.len() && keys[i] == k;
                    assert(keys[i].0 <= now);
                }
            }
        }
        self.finish(p)
    }
}
