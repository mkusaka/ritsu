//! Executable models of a held queue and one gated lookout observation.
#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "crates/verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "crates/ritsu-core-proto/src/publication.rs"]
mod publication;
use publication::Queued;
#[path = "crates/ritsu-core-proto/src/runtime/queue.rs"]
mod physical;
#[path = "crates/ritsu-core-proto/src/runtime/arming.rs"]
mod arming;
use physical::Queue;
use vstd::prelude::*;
fn main() {}

verus! {
const WATCH: u64 = 1; // Only equality to the default interval is used.
fn lookout_watches(watch: Option<u64>, adaptive: bool) -> (on: bool)
    ensures on == (adaptive && watch == Some(WATCH)),
/* LOOKOUT_MODE */

fn duty_watched(watch: Option<u64>, owned: bool, adaptive: bool) -> (out: bool)
    ensures out == (!owned && watch.is_some() && !(adaptive && watch == Some(WATCH))),
        owned || adaptive && watch == Some(WATCH) ==> !out,
/* WATCHED */

struct Pile { worker: usize, spare: bool }
impl Pile {
    fn grown(worker: usize, movable: usize) -> (out: Self)
        ensures out.worker == worker, out.spare == (movable >= 2),
    /* GROWN */

    fn behind(worker: usize, movable: usize) -> (out: Self)
        ensures out.worker == worker, out.spare == (movable >= 1),
    /* BEHIND */
}

struct Worker { number: usize, movable: Sample<usize> }
struct Locked<T, R> { worker: Worker, queue: Queue<T, R> }
struct Empty(usize);
impl Empty {
    fn seen<T,R>(worker: usize, lock: &mut Queue<T,R>) -> (empty: Self)
        requires old(lock).size() == old(lock).fixed().len(),
        ensures *final(lock) == *old(lock), empty.0 == worker,
    { Self(worker) }
}

// Record a withdrawal request, not the native RMW or a wake receipt.
struct Duty { withdrawn: Option<usize>, used: bool }
impl Duty {
    fn withdraw(&mut self, empty: Empty)
        ensures final(self).withdrawn == Some(empty.0), final(self).used == old(self).used,
    { self.withdrawn = Some(empty.0); }
    fn is_used(&self) -> (used: bool) ensures used == self.used { self.used }
}

impl<T,R> Locked<T,R> {
    fn has_offer(&mut self, duty: &mut Duty) -> (out: bool)
        requires old(self).queue.size() <= usize::MAX,
        ensures *final(self) == *old(self),
            out == (old(self).queue.size() > old(self).queue.fixed().len()),
            final(duty).withdrawn == if out { old(duty).withdrawn } else { Some(old(self).worker.number) },
    /* HAS_OFFER */

    fn pile(&self) -> (out: Pile)
        requires self.queue.size() <= usize::MAX,
        ensures out.worker == self.worker.number,
            out.spare == (self.queue.size() >= self.queue.fixed().len() + 2),
    /* PILE */
}

// Each observation is a value from one load, not a simultaneous snapshot.
struct Sample<T> { value: T }
impl<T: Copy> Sample<T> {
    fn load(&self, _: Order) -> (out: T) ensures out == self.value { self.value }
}
enum Order { Relaxed }
use Order::Relaxed;
struct Driver { duty: Duty, requested: bool }
impl Driver {
    fn rescue(&mut self) ensures final(self).requested, final(self).duty == old(self).duty {
        self.requested = true;
    }
}
struct Shared { workers: Vec<Worker> }

struct WorkOwner<T, R> { pinned: Sample<usize>, locked: Locked<T, R> }
impl<T,R> WorkOwner<T,R> {
    fn lock(&mut self) -> (out: &mut Locked<T,R>)
        ensures *out == old(self).locked, *final(out) == final(self).locked,
            final(self).pinned == old(self).pinned,
    { &mut self.locked }
}
struct QueueDriver { duty: Duty }
struct WorkQueues<T,R> { workers: Vec<WorkOwner<T,R>>, driver: QueueDriver }
impl<T,R> WorkQueues<T,R> {
    fn has_work(&mut self, me: usize) -> (out: bool)
        requires me < old(self).workers.len(), old(self).workers@[me as int].locked.queue.size() <= usize::MAX,
        ensures ({ let owner = old(self).workers@[me as int];
            out == (owner.pinned.value > 0 || owner.locked.queue.size() > 0)
            && (!out ==> final(self).driver.duty.withdrawn == Some(owner.locked.worker.number))
        }),
    /* HAS_WORK */
}

spec fn bit(w: usize) -> u64 { 1u64 << w }
spec fn awake(asleep: u64, w: usize) -> bool { asleep & bit(w) == 0 }

fn mixed_sample(worker: &Worker, asleep: u64, before: &[u32], now: &[u32]) -> (out: (u64, bool))
    requires worker.number < 64, worker.number < before.len(), worker.number < now.len(),
    ensures ({
        let w = worker.number;
        let available = awake(asleep,w) && worker.movable.value != 0;
        out.0 == if available && before@[w as int] == now@[w as int] { bit(w) } else { 0 }
        && out.1 == (available && before@[w as int] != now@[w as int])
    }),
{
    use arming::{waiting_work, Work};
    let mut help = 0u64;
    let mut retry = false;
    /* MIXED */
    (help, retry)
}

// A continuously mixed gate gets one or two observations of the same visible
// owner. This ends at a confirmed offer, before Duty arbitrates a caller.
fn shared_confirmation(worker: &Worker, gate: &mut arming::State, asleep: u64,
                       before: &[u32], stable: &[u32]) -> (out: (u8, u64))
    requires !old(gate).stopped, !old(gate).resting,
        0 < old(gate).sleepers < stable.len(), before.len() == stable.len(),
        worker.number < 64, worker.number < stable.len(),
        awake(asleep, worker.number), worker.movable.value > 0,
    ensures !final(gate).resting, final(gate).sleepers == old(gate).sleepers,
        out.0 == if before@[worker.number as int] == stable@[worker.number as int] { 1u8 } else { 2u8 },
        out.1 == bit(worker.number),
{
    let w = worker.number;
    assert(bit(w) != 0) by(bit_vector) requires w < 64, {};
    let action = gate.look(before, stable);
    assert(action is Wait);
    let (help, _) = mixed_sample(worker, asleep, before, stable);
    if help != 0 { return (1, help); }
    let action = gate.look(stable, stable);
    assert(action is Wait);
    (2, mixed_sample(worker, asleep, stable, stable).0)
}

fn search(checked: &mut bool, found: bool) -> (out: bool)
    ensures *final(checked), out == found,
{
    *checked = true;
    found
}

// An ordinary shared park is reached only through the empty-work branch.
// Search may serve a different offer; this does not promise a target steal.
fn before_ordinary_park(found: bool) -> (out: (bool, bool))
    ensures out.1 == !found, out.1 ==> out.0,
{
    let mut checked = false;
    let mut park = false;
    /* BEFORE_PARK */
    (checked, park)
}

impl Shared {
    fn owned_sample(&self, w: usize, asleep: u64, first: bool, before: &[u32], now: &[u32],
                    driver: &mut Driver) -> (out: (u64, bool, bool))
        requires w < 64, w < self.workers.len(), w < before.len(), w < now.len(), !old(driver).requested,
        ensures final(driver).duty == old(driver).duty,
            out.0 == if awake(asleep,w) && !first && before@[w as int] == now@[w as int]
                   && self.workers@[w as int].movable.value != 0 { bit(w) } else { 0 },
            out.1 == (awake(asleep,w) && (first || before@[w as int] != now@[w as int])
                   && (old(driver).duty.used || self.workers@[w as int].movable.value != 0)),
            out.2 == (awake(asleep,w) && !first && before@[w as int] == now@[w as int] && old(driver).duty.used),
            out.2 == final(driver).requested,
    {
        let mut help = 0u64;
        let mut retry = false;
        /* OWNED_LOOP */
        (help, retry, driver.requested)
    }
}

// With Duty's watched bit false, a distinct lookout uses the real gate. Two
// matching awake observations at a live gate, even with no sleepers, request
// the eligible owned queue's rescue. This is not a successful steal or wake.
fn owned_confirmation(shared: &Shared, gate: &mut arming::State, w: usize, asleep: u64,
                      before: &[u32], now: &[u32], driver: &mut Driver) -> (help: u64)
    requires !old(gate).stopped, !old(gate).resting, !old(gate).quiet,
        w < 64, w < shared.workers.len(), w < now.len(), before.len() == now.len(),
        awake(asleep,w), !old(driver).requested,
    ensures help == if before@[w as int] == now@[w as int] && shared.workers@[w as int].movable.value != 0
        { bit(w) } else { 0 },
        final(driver).requested == (before@[w as int] == now@[w as int] && old(driver).duty.used),
{
    let action = gate.look(before, now);
    match action {
        arming::Action::Wait | arming::Action::Collect => shared.owned_sample(w, asleep, false, before, now, driver).0,
        _ => 0,
    }
}
}
