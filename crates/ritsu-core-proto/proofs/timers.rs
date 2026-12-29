#![feature(proc_macro_hygiene)]
use std::collections::BTreeMap;
use vstd::{laws_cmp::obeys_cmp, prelude::*, std_specs::btree::*, std_specs::iter::IteratorSpec};

// Only the order of Instant matters under the store lock.
type Instant = u128;
type Key = (Instant, u64);
#[path = "../src/timers/queue.rs"]
mod queue;
fn main() {}

verus! {
spec fn before(k: Key, j: Key) -> bool {
    k.0 < j.0 || (k.0 == j.0 && k.1 < j.1)
}

spec fn minimum<W>(q: Map<Key, W>, k: Key) -> bool {
    q.contains_key(k) && forall|j: Key| #[trigger] q.contains_key(j) ==> k == j || before(k, j)
}

impl<U, W> queue::Waiting<U, W> {
    spec fn valid(&self) -> bool {
        btree_map_wf(&self.timers) &&
        (self.one.is_some() <==> !self.timers@.dom().is_empty()) &&
        forall|k: Key| #[trigger] self.timers@.contains_key(k) ==> 0 < k.1 <= self.last
    }

    spec fn released(&self, prior: &Self, out: Option<U>) -> bool {
        self.last == prior.last && self.valid() &&
        if self.one.is_some() { self.one == prior.one && out.is_none() }
        else { out == prior.one }
    }
}

#[verifier::prophetic]
spec fn published<W, F: FnOnce(Option<Instant>)>(q: Map<Key, W>, publish: F) -> bool {
    if q.dom().is_empty() { publish.ensures((None,), ()) }
    else { exists|k: Key| #[trigger] minimum(q, k) && publish.ensures((Some(k.0),), ()) }
}

// keys is a ghost log so equal wakers do not obscure which registration fired.
spec fn prefix<W>(q: Map<Key, W>, r: Map<Key, W>, keys: Seq<Key>, now: Instant,
                  base: Seq<W>, batch: Seq<W>) -> bool {
    &&& batch.len() == base.len() + keys.len()
    &&& batch.take(base.len() as int) == base
    &&& r.dom().len() + keys.len() == q.dom().len()
    &&& forall|k: Key| #[trigger] r.contains_key(k) <==> q.contains_key(k) && !keys.contains(k)
    &&& forall|k: Key| #[trigger] r.contains_key(k) ==> r[k] == q[k]
    &&& forall|i: int| 0 <= i < keys.len() ==> {
        &&& q.contains_key(#[trigger] keys[i]) && keys[i].0 <= now
        &&& batch[base.len() + i] == q[keys[i]]
        &&& forall|k: Key| #[trigger] r.contains_key(k) ==> before(keys[i], k)
    }
    &&& forall|i: int, j: int| 0 <= i < j < keys.len() ==> before(#[trigger] keys[i], #[trigger] keys[j])
}

proof fn extend<W>(q: Map<Key, W>, r: Map<Key, W>, keys: Seq<Key>, now: Instant,
                   base: Seq<W>, batch: Seq<W>, k: Key)
    requires prefix(q, r, keys, now, base, batch), minimum(r, k), k.0 <= now,
    ensures prefix(q, r.remove(k), keys.push(k), now, base, batch.push(r[k])),
{
    assert(r.remove(k).dom() =~= r.dom().remove(k));
    assert(batch.push(r[k]).take(base.len() as int) =~= base);
    assert forall|j: Key| #[trigger] r.remove(k).contains_key(j) <==>
        q.contains_key(j) && !keys.push(k).contains(j) by {
        if j == k { assert(keys.push(k)[keys.len() as int] == j); }
        if keys.contains(j) {
            let i = choose|i: int| 0 <= i < keys.len() && keys[i] == j;
            assert(keys.push(k)[i] == j);
        }
        if keys.push(k).contains(j) {
            let i = choose|i: int| 0 <= i < keys.push(k).len() && keys.push(k)[i] == j;
            if i < keys.len() { assert(keys[i] == j); }
        }
    }
    assert forall|i: int| 0 <= i < keys.len() implies before(#[trigger] keys[i], k) by {}
}

// A target due at this cut is detached at a unique position, including
// when several registrations have identical wakers or equal deadlines.
proof fn delivered<W>(q: Map<Key, W>, r: Map<Key, W>, keys: Seq<Key>, now: Instant,
                      base: Seq<W>, batch: Seq<W>, target: Key)
    requires prefix(q, r, keys, now, base, batch), q.contains_key(target), target.0 <= now,
        forall|k: Key| #[trigger] r.contains_key(k) ==> k.0 > now,
    ensures exists|i: int| 0 <= i < keys.len() && #[trigger] keys[i] == target &&
        batch[base.len() + i] == q[target] &&
        forall|j: int| 0 <= j < keys.len() && j != i ==> #[trigger] keys[j] != target,
{
    assert(!r.contains_key(target));
    let i = choose|i: int| 0 <= i < keys.len() && keys[i] == target;
    assert forall|j: int| 0 <= j < keys.len() && j != i implies #[trigger] keys[j] != target by {}
}

// Either order of fire and cancellation, followed by a reset at an arbitrary
// deadline and delayed operations on the old registration.
fn race<W>(s: &mut queue::Waiting<(), W>, k: Key, now: Instant, cancel_first: bool,
           due: Instant, replacement: W, mut stale: W, batch: &mut Vec<W>)
    requires old(s).valid(), old(s).last < u64::MAX, old(s).timers@.contains_key(k), k.0 <= now,
    ensures final(s).valid(), final(s).timers@.contains_key((due, final(s).last)),
        final(s).timers@[(due, final(s).last)] == replacement, !final(s).timers@.contains_key(k),
{
    if cancel_first {
        let (removed, _) = s.cancel(k, |_| {});
        assert(removed == Some(old(s).timers@[k]));
    }
    let ghost q = s.timers@;
    s.fire(now, batch, |_| {});
    let ghost keys = choose|keys: Seq<Key>| prefix(q, s.timers@, keys, now, old(batch)@, batch@);
    if cancel_first {
        assert forall|i: int| 0 <= i < keys.len() implies #[trigger] keys[i] != k by {}
    } else {
        proof { delivered(q, s.timers@, keys, now, old(batch)@, batch@, k); }
    }
    let (new, _) = s.add(due, replacement, || (), |_| {});
    assert(new != k);
    let renewed = s.renew(k, &mut stale);
    assert(!renewed);
    let (removed, released) = s.cancel(k, |_| {});
    assert(removed.is_none() && released.is_none());
}

// vstd has keys and remove, not first_entry. Refine the standard library
// cursor to a minimum key and an exclusive borrow of the same tree.
fn head<W>(map: &BTreeMap<Key, W>) -> (out: Option<Key>)
    requires btree_map_wf(map),
    ensures match out { Some(k) => minimum(map@, k), None => map@ == Map::<Key, W>::empty() },
{
    let keys = map.keys();
    proof {
        let ks = keys.remaining();
        assert(key_obeys_cmp_spec::<Key>());
        assert(ks.unref().to_set() == map@.dom());
        assert(increasing_seq(ks));
        assert(obeys_cmp::<Key>());
        if ks.len() > 0 {
            assert(ks.unref().to_set().contains(ks.unref()[0]));
            assert forall|j: Key| #[trigger] map@.contains_key(j) implies *ks[0] == j || before(*ks[0], j) by {
                assert(ks.unref().contains(j));
                let i = choose|i: int| 0 <= i < ks.unref().len() && ks.unref()[i] == j;
                assert(*ks[i] == j);
                if i > 0 {
                    assert(<&Key as vstd::std_specs::cmp::OrdSpec>::cmp_spec(&ks[0], &ks[i]) is Less);
                    assert(<Key as vstd::std_specs::cmp::OrdSpec>::cmp_spec(ks[0], ks[i]) is Less);
                }
            }
        } else {
            assert(ks.unref() =~= Seq::<Key>::empty());
            assert(map@ =~= Map::<Key, W>::empty());
        }
    }
    let mut iter = keys;
    iter.next().copied()
}

struct Entry<'a, W> {
    key: Key,
    map: &'a mut BTreeMap<Key, W>,
}

fn first_entry<W>(map: &mut BTreeMap<Key, W>) -> (out: Option<Entry<'_, W>>)
    requires btree_map_wf(old(map)),
    ensures match out {
        Some(e) => minimum(old(map)@, e.key) && *e.map == *old(map) && *final(map) == *final(e.map),
        None => old(map)@ == Map::<Key, W>::empty() && *final(map) == *old(map),
    },
{
    let key = head(map)?;
    Some(Entry { key, map })
}

impl<'a, W> Entry<'a, W> {
    fn key(&self) -> (k: &Key) ensures *k == self.key { &self.key }

    fn remove(self) -> (w: W)
        requires btree_map_wf(self.map), self.map@.contains_key(self.key),
        ensures w == old(self.map)@[self.key], btree_map_wf(final(self.map)),
            final(self.map)@ == old(self.map)@.remove(self.key),
    {
        self.map.remove(&self.key).unwrap()
    }
}
}
