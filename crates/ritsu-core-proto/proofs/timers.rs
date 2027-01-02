#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "support/requests.rs"]
mod delivery;
use std::{collections::BTreeMap, sync, task::Waker};
use queue::Waiting;
#[path = "../../ritsu/src/core/timers/detach.rs"]
mod detach;
use vstd::atomic::{PAtomicU64, PermissionU64};
use vstd::{laws_cmp::obeys_cmp, prelude::*, std_specs::btree::*, std_specs::iter::IteratorSpec};

// The queue uses only the order. The alarm uses nanosecond arithmetic too.
type Instant = u128;
type Duration = u128;
type Key = (Instant, u64);
#[path = "../../ritsu/src/core/time/range.rs"]
mod range;
#[path = "../../ritsu/src/core/timers/deadline.rs"]
mod deadline;
#[path = "../src/sys/alarm/arm.rs"]
mod arm;
#[path = "../../ritsu/src/core/timers/queue.rs"]
mod queue;
fn main() {}

verus! {
const DAY: Duration = 86_400_000_000_000;
const CENTURY: Duration = 100 * 365 * DAY;

// Translate the origin so the last representable instant is u128::MAX.
trait ClockOps: Sized {
    spec fn nanos(&self) -> int;
    fn saturating_duration_since(self, begin: Instant) -> (out: Duration)
        ensures out == if self.nanos() > begin { self.nanos() - begin } else { 0int };
    fn as_nanos(&self) -> (out: u128) ensures out == self.nanos();
    fn from_nanos(n: u64) -> (out: Duration) ensures out == n;
}
impl ClockOps for u128 {
    spec fn nanos(&self) -> int { *self as int }
    fn saturating_duration_since(self, begin: Instant) -> Duration { self.saturating_sub(begin) }
    fn as_nanos(&self) -> u128 { *self }
    fn from_nanos(n: u64) -> Duration { n as u128 }
}

// Each index is read once. These are observations, not a simultaneous snapshot.
struct Store<U> { sample: u64, unused: U }
impl<U> Store<U> {
    fn read_first(&self) -> (out: u64) ensures out == self.sample { self.sample }
}

spec fn offset(begin: Instant, time: Instant) -> int {
    if time <= begin { 0 } else if time - begin >= u64::MAX { u64::MAX - 1 } else { time - begin }
}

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

struct Publication<'a> {
    begin: Instant,
    slot: &'a PAtomicU64,
    perm: Tracked<PermissionU64>,
}

impl<'a> Publication<'a> {
    spec fn value(&self) -> u64 { self.perm@.view().value }
    spec fn valid(&self) -> bool { self.perm@.view().patomic == self.slot.id() }
    spec fn same(&self, p: &Self) -> bool {
        self.valid() && self.slot == p.slot && self.begin == p.begin
    }
    spec fn published<W>(&self, p: &Self, q: Map<Key, W>) -> bool {
        self.same(p) && represents(self.begin, self.value(), q)
    }
    fn read(&self) -> (out: u64) requires self.valid(), ensures out == self.value() {
        self.slot.load(Tracked(self.perm.borrow()))
    }
    fn write(&mut self, value: u64)
        requires old(self).valid(),
        ensures final(self).same(old(self)), final(self).value() == value,
    {
        self.slot.store(Tracked(self.perm.borrow_mut()), value);
    }
}

spec fn represents<W>(begin: Instant, value: u64, q: Map<Key, W>) -> bool {
    if q.dom().is_empty() { value == u64::MAX }
    else { exists|k: Key| #[trigger] minimum(q, k) && value == offset(begin, k.0) }
}

proof fn lower_bound<W>(begin: Instant, word: u64, q: Map<Key, W>)
    requires represents(begin, word, q),
    ensures word < u64::MAX ==> begin + word <= u128::MAX,
        forall|k: Key| #[trigger] q.contains_key(k) ==> word < u64::MAX && word <= offset(begin, k.0),
{
    if !q.dom().is_empty() {
        let first = choose|k: Key| #[trigger] minimum(q, k) && word == offset(begin, k.0);
        assert forall|k: Key| #[trigger] q.contains_key(k) implies word < u64::MAX && word <= offset(begin, k.0) by {
            assert(first.0 <= k.0);
        }
    }
}

// The induction base and one arbitrary locked transition. Once an issued
// key is absent, no later transition can put it back, even at the same time.
fn empty<U, W>(begin: Instant) {
    let s = queue::Waiting::<U, W>::new();
    let (slot, perm) = PAtomicU64::new(deadline::NEVER);
    let p = Publication { begin, slot: &slot, perm };
    assert(p.valid() && s.valid() && represents(begin, p.value(), s.timers@));
}

enum Change<W> { Add(Instant, W), Renew(Key, W), Cancel(Key), Fire(Instant) }

fn step<U, W>(s: &mut queue::Waiting<U, W>, p: &mut Publication, change: Change<W>,
              take: impl FnOnce() -> U, batch: &mut Vec<W>) -> (out: (Option<U>, bool))
    requires old(p).valid(), old(s).valid(), represents(old(p).begin, old(p).value(), old(s).timers@),
        change is Add ==> old(s).last < u64::MAX && take.requires(()),
    ensures final(s).valid(), final(p).published(old(p), final(s).timers@),
        final(s).last >= old(s).last,
        forall|k: Key| k.1 <= old(s).last && !old(s).timers@.contains_key(k) ==>
            !#[trigger] final(s).timers@.contains_key(k),
        out.0.is_some() == (old(s).one.is_some() && final(s).one.is_none()),
        out.0.is_some() ==> out.0 == old(s).one,
        out.1 ==> change is Add && final(s).last > old(s).last,
        !out.1 ==> final(p).value() >= old(p).value(),
        old(s).one.is_some() && final(s).one.is_some() ==> final(s).one == old(s).one,
        old(s).one.is_none() && final(s).one.is_some() ==> change is Add && take.ensures((), final(s).one.unwrap()),
{
    let out = match change {
        Change::Add(due, w) => {
            let (key, first) = s.add(due, w, take, p);
            assert(!first ==> !minimum(s.timers@, key));
            (None, first)
        },
        Change::Renew(k, mut w) => {
            s.renew(k, &mut w);
            assert(s.timers@.dom() =~= old(s).timers@.dom());
            proof {
                if !s.timers@.dom().is_empty() {
                    let first = choose|j: Key| #[trigger] minimum(old(s).timers@, j)
                        && p.value() == offset(p.begin, j.0);
                    assert(minimum(s.timers@, first));
                }
            }
            (None, false)
        },
        Change::Cancel(k) => (s.cancel(k, p).1, false),
        Change::Fire(now) => (s.fire(now, batch, p), false),
    };
    proof {
        if !out.1 && !s.timers@.dom().is_empty() {
            let head = choose|k: Key| #[trigger] minimum(s.timers@, k)
                && p.value() == offset(p.begin, k.0);
            assert(old(s).timers@.contains_key(head));
            lower_bound(old(p).begin, old(p).value(), old(s).timers@);
        }
    }
    out
}

// Project an uninterrupted wait onto one store. A new role or a new locked
// alarm scan starts a fresh window at *each* load, not at a common cut.
struct Window {
    sample: u64,
    through: u64,
    worker: usize,
    // First results since the load: awaiting a role read or directed to
    // the holder. Removing a key cannot withdraw the obligation.
    owed: Map<u64, Option<usize>>,
}

impl Window {
    spec fn valid(self, word: u64, last: u64) -> bool {
        &&& self.through <= last
        &&& forall|id: u64| #[trigger] self.owed.contains_key(id) ==> self.through < id <= last &&
            (self.owed[id].is_none() || self.owed[id] == Some(self.worker))
        &&& self.sample <= word || !self.owed.dom().is_empty()
    }
}

fn sample<U, W>(s: &Waiting<U, W>, p: &Publication, worker: usize) -> (out: (Store<()>, Ghost<Window>))
    requires p.valid(), represents(p.begin, p.value(), s.timers@),
    ensures out.1@.valid(p.value(), s.last), out.1@.owed.dom().is_empty(), out.1@.worker == worker,
        out.1@.sample == out.0.sample, out.1@.through == s.last,
        represents(p.begin, out.0.sample, s.timers@),
{
    let word = p.read();
    (Store { sample: word, unused: () },
     Ghost(Window { sample: word, through: s.last, worker, owed: Map::empty() }))
}

// This step can repeat while a scan is still reading other stores, after
// arming, or while any number of earlier registrations are in flight.
fn advance<U, W>(s: &mut Waiting<U, W>, p: &mut Publication, change: Change<W>,
                 take: impl FnOnce() -> U, batch: &mut Vec<W>, Ghost(w): Ghost<Window>)
                 -> (out: (bool, Ghost<Window>))
    requires w.valid(old(p).value(), old(s).last), old(p).valid(), old(s).valid(),
        represents(old(p).begin, old(p).value(), old(s).timers@),
        change is Add ==> old(s).last < u64::MAX && take.requires(()),
    ensures final(s).valid(), final(p).published(old(p), final(s).timers@),
        out.1@.valid(final(p).value(), final(s).last),
        out.1@.sample == w.sample, out.1@.through == w.through, out.1@.worker == w.worker,
        out.1@.owed == if out.0 { w.owed.insert(final(s).last, None) } else { w.owed },
        out.0 ==> change is Add && final(s).last > old(s).last,
{
    let (_, first) = step(s, p, change, take, batch);
    let ghost owed = if first { w.owed.insert(s.last, None) } else { w.owed };
    assert(first ==> owed.contains_key(s.last));
    (first, Ghost(Window { owed, ..w }))
}

// Any outstanding first result can reach its role read next. Duty::waiter
// gives this callback contract while the queue holder retains its place.
fn route(current: Option<usize>, waiter: impl FnOnce() -> Option<usize>,
         Ghost(w): Ghost<Window>, Ghost(id): Ghost<u64>, Ghost(word): Ghost<u64>, Ghost(last): Ghost<u64>)
    -> (out: (Option<usize>, Ghost<Window>))
    requires w.valid(word, last), w.owed.contains_key(id), w.owed[id].is_none(),
        current != Some(w.worker), waiter.requires(()),
        forall|r: Option<usize>| #[trigger] waiter.ensures((), r) ==> r == Some(w.worker),
    ensures out.0 == Some(w.worker), out.1@.valid(word, last),
        out.1@ == (Window { owed: w.owed.insert(id, out.0), ..w }),
{
    let to = deadline::hasten(true, current, waiter);
    let ghost owed = w.owed.insert(id, to);
    assert(owed.contains_key(id));
    (to, Ghost(Window { owed, ..w }))
}

// An arbitrary vector of observations from any number of stores. In
// particular this covers every key still present since its store was read.
fn cover<U, W>(begin: Instant, stores: &[Store<U>], Ghost(trees): Ghost<Seq<Map<Key, W>>>,
               now: Instant, current: &mut Option<Instant>, set: impl FnOnce(Instant, Duration))
    requires trees.len() == stores.len(), begin <= now,
        forall|j: int| 0 <= j < stores.len() ==> represents(begin, #[trigger] stores@[j].sample, trees[j]),
        forall|at: Instant, left: Duration| #[trigger] set.requires((at, left)),
    ensures
        forall|j: int| 0 <= j < stores.len() && #[trigger] stores@[j].sample < u64::MAX ==>
            final(current).is_some() && final(current).unwrap() <= begin + stores@[j].sample,
        forall|j: int, k: Key| 0 <= j < trees.len() && #[trigger] trees[j].contains_key(k) ==>
            final(current).is_some() && final(current).unwrap() <= if k.0 < begin { begin } else { k.0 },
{
    assert forall|j: int| 0 <= j < stores.len() && #[trigger] stores@[j].sample < u64::MAX
        implies begin + stores@[j].sample <= u128::MAX by {
        lower_bound(begin, stores@[j].sample, trees[j]);
    }
    let first = deadline::first(begin, stores);
    if let Some(due) = first {
        arm::update(current, due, now, set);
    }
    assert forall|j: int, k: Key| 0 <= j < trees.len() && #[trigger] trees[j].contains_key(k) implies
        current.is_some() && current.unwrap() <= (if k.0 < begin { begin } else { k.0 }) by {
        lower_bound(begin, stores@[j].sample, trees[j]);
        assert(stores@[j].sample <= offset(begin, k.0));
        assert(first.is_some() && first.unwrap() <= begin + stores@[j].sample);
    }
}

// Compose the scan with any later store history. A live key need not
// have been in the sampled tree. An earlier independent limit is harmless.
fn live<U, W>(s: &Waiting<U, W>, p: &Publication, Ghost(w): Ghost<Window>,
              stores: &[Store<()>], Ghost(trees): Ghost<Seq<Map<Key, W>>>, Ghost(i): Ghost<int>,
              movable: bool, now: Instant, target: &mut Option<Instant>, set: impl FnOnce(Instant, Duration))
    requires represents(p.begin, p.value(), s.timers@), w.valid(p.value(), s.last),
        0 <= i < stores.len(), w.sample == stores@[i].sample,
        trees.len() == stores.len(), p.begin <= now,
        forall|j: int| 0 <= j < stores.len() ==> represents(p.begin, #[trigger] stores@[j].sample, trees[j]),
        forall|at: Instant, left: Duration| #[trigger] set.requires((at, left)),
    ensures forall|k: Key| #[trigger] s.timers@.contains_key(k) ==>
        (final(target).is_some() && final(target).unwrap() <= (if k.0 < p.begin { p.begin } else { k.0 })) ||
        exists|id: u64| #[trigger] w.owed.contains_key(id) && w.through < id <= s.last &&
            (w.owed[id].is_none() || w.owed[id] == Some(w.worker)),
{
    if movable {
        cover::<(), W>(p.begin, stores, Ghost(trees), now, target, set);
    } else {
        assert forall|j: int| 0 <= j < stores.len() && #[trigger] stores@[j].sample < u64::MAX
            implies p.begin + stores@[j].sample <= u128::MAX by {
            lower_bound(p.begin, stores@[j].sample, trees[j]);
        }
        *target = deadline::first(p.begin, stores);
    }
    proof {
        assert(w.sample < u64::MAX ==> target.is_some() && target.unwrap() <= p.begin + w.sample);
        lower_bound(p.begin, p.value(), s.timers@);
        if !w.owed.dom().is_empty() {
            let id = w.owed.dom().choose();
            assert(w.owed.contains_key(id));
        }
    }
}

// A key present at the sample cannot be skipped once due. Between that
// sample and the lock, arbitrary operations may change all the other keys.
fn service<U, W>(s: &mut queue::Waiting<U, W>, p: &mut Publication, now: Instant,
                 Ghost(sample): Ghost<Map<Key, W>>, first: u64, target: Key, batch: &mut Vec<W>)
    requires old(p).valid(), old(s).valid(), represents(old(p).begin, first, sample),
        sample.contains_key(target), target.0 <= now, old(s).timers@.contains_key(target),
    ensures !final(s).timers@.contains_key(target), final(s).valid(),
        final(p).published(old(p), final(s).timers@),
        exists|i: int| old(batch)@.len() <= i < final(batch)@.len() &&
            #[trigger] final(batch)@[i] == old(s).timers@[target],
{
    proof { lower_bound(p.begin, first, sample); }
    let ready = deadline::possibly_due(p.begin, first, now);
    assert(first != u64::MAX && ready);
    let _released = s.fire(now, batch, p);
    proof {
        let keys = choose|keys: Seq<Key>| prefix(old(s).timers@, s.timers@, keys, now, old(batch)@, batch@);
        delivered(old(s).timers@, s.timers@, keys, now, old(batch)@, batch@, target);
        let i = choose|i: int| 0 <= i < keys.len() && keys[i] == target;
        assert(batch@[old(batch)@.len() + i] == old(s).timers@[target]);
    }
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

// Even when two different far deadlines saturate to the same published
// value, the full key, not the hint, decides whether a registration fires.
fn far<U, W>(s: &mut queue::Waiting<U, W>, p: &mut Publication, after: Duration,
             now: Instant, w: W, take: impl FnOnce() -> U, batch: &mut Vec<W>)
    requires old(s).valid(), old(s).last < u64::MAX, old(p).valid(), take.requires(()),
        now < u128::MAX, now < old(p).begin + after,
        old(p).begin + after > u128::MAX ==> now < old(p).begin + CENTURY,
{
    let due = range::later(p.begin, after);
    assert(now < due);
    let (key, _) = s.add(due, w, take, p);
    let _released = s.fire(now, batch, p);
    assert(s.timers@.contains_key(key));
    let (removed, _) = s.cancel(key, p);
    assert(removed == Some(w));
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

spec fn cut(q: Map<Key, Waker>, now: Instant, base: Seq<Waker>, batch: Seq<Waker>) -> bool {
    exists|r: Map<Key, Waker>, keys: Seq<Key>| #[trigger] prefix(q, r, keys, now, base, batch) &&
        forall|k: Key| #[trigger] r.contains_key(k) ==> k.0 > now
}

// At the driver boundary, base includes earlier stores and readiness; later
// stores may have appended any suffix. The receipt index, not the Waker,
// identifies the registration. This theorem takes the caller's log, so an
// earlier call (even to this very Waker) cannot serve as a receipt.
spec fn served(q: Map<Key, Waker>, now: Instant, keys: Seq<Key>, start: nat, calls: Seq<Waker>) -> bool {
    forall|k: Key| #[trigger] q.contains_key(k) && k.0 <= now ==> exists|i: int|
        0 <= i < keys.len() && #[trigger] keys[i] == k && start <= start + i < calls.len() &&
        calls[start + i] == q[k] &&
        forall|j: int| 0 <= j < keys.len() && j != i ==> #[trigger] keys[j] != k
}

proof fn receipts(q: Map<Key, Waker>, now: Instant, base: Seq<Waker>, batch: Seq<Waker>,
                  end: int, prior: Seq<Waker>, calls: Seq<Waker>)
    requires 0 <= end <= batch.len(), cut(q, now, base, batch.take(end)), calls == prior + batch,
    ensures exists|keys: Seq<Key>| keys.len() + base.len() == end &&
        #[trigger] served(q, now, keys, prior.len() + base.len(), calls),
{
    let (r, keys) = choose|r: Map<Key, Waker>, keys: Seq<Key>| prefix(q, r, keys, now, base, batch.take(end)) &&
        forall|k: Key| #[trigger] r.contains_key(k) ==> k.0 > now;
    assert forall|k: Key| #[trigger] q.contains_key(k) && k.0 <= now implies exists|i: int|
        0 <= i < keys.len() && #[trigger] keys[i] == k &&
        prior.len() + base.len() <= prior.len() + base.len() + i < calls.len() &&
        calls[prior.len() + base.len() + i] == q[k] &&
        forall|j: int| 0 <= j < keys.len() && j != i ==> #[trigger] keys[j] != k by {
        delivered(q, r, keys, now, base, batch.take(end), k);
        let i = choose|i: int| 0 <= i < keys.len() && keys[i] == k;
        assert(batch.take(end)[base.len() + i] == q[k]);
        assert(calls[prior.len() + base.len() + i] == q[k]);
    }
    assert(served(q, now, keys, prior.len() + base.len(), calls));
}
}

// The last visited store. For any earlier store apply receipts at its cut:
// every subsequent cut preserves the entire incoming prefix.
#[verus_spec(
    with Tracked(log): Tracked<&mut delivery::Log>
    requires std_specs::guarded(&guard).valid(), old(p).valid(),
    ensures final(batch)@.len() == 0,
        exists|keys: Seq<Key>| final(log).calls.len() == old(log).calls.len() + old(batch)@.len() + keys.len() &&
            #[trigger] served(std_specs::guarded(&guard).timers@, now, keys,
                old(log).calls.len() + old(batch)@.len(), final(log).calls),
)]
fn dispatch<U>(guard: sync::MutexGuard<'_, Waiting<U, Waker>>, now: Instant,
               batch: &mut Vec<Waker>, p: &mut Publication) {
    proof_with! { Tracked(log) }
    let _released = detach::detach(guard, now, batch, p);
    proof_decl! { let ghost all = batch@; }
    proof_with! { Tracked(log) }
    delivery::requests::deliver(batch);
    proof! {
        assert(all.take(all.len() as int) =~= all);
        receipts(std_specs::guarded(&guard).timers@, now, old(batch)@, all, all.len() as int,
                 old(log).calls, log.calls);
    }
}

verus! {

// Either order of fire and cancellation, followed by a reset at an arbitrary
// deadline and delayed operations on the old registration.
fn race<W>(s: &mut queue::Waiting<(), W>, k: Key, now: Instant, cancel_first: bool,
           due: Instant, replacement: W, mut stale: W, batch: &mut Vec<W>, p: &mut Publication)
    requires old(p).valid(), old(s).valid(), old(s).last < u64::MAX, old(s).timers@.contains_key(k), k.0 <= now,
    ensures final(s).valid(), final(s).timers@.contains_key((due, final(s).last)),
        final(s).timers@[(due, final(s).last)] == replacement, !final(s).timers@.contains_key(k),
{
    if cancel_first {
        let (removed, _) = s.cancel(k, p);
        assert(removed == Some(old(s).timers@[k]));
    }
    let ghost q = s.timers@;
    s.fire(now, batch, p);
    let ghost keys = choose|keys: Seq<Key>| prefix(q, s.timers@, keys, now, old(batch)@, batch@);
    if cancel_first {
        assert forall|i: int| 0 <= i < keys.len() implies #[trigger] keys[i] != k by {}
    } else {
        proof { delivered(q, s.timers@, keys, now, old(batch)@, batch@, k); }
    }
    let (new, _) = s.add(due, replacement, || (), p);
    assert(new != k);
    let renewed = s.renew(k, &mut stale);
    assert(!renewed);
    let (removed, released) = s.cancel(k, p);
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

// The proof harness supplies these modules at its root.
mod moving_core {
    pub(crate) use crate::*;
}
