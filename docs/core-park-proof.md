# Can a worker miss work?

A token protects a worker once a publisher reaches its seat. That is only
one part of proving that every queued task gets service. Where a wake is skipped because of a
value read elsewhere, [the audit](core-skipped-wakes.md) names who is responsible.

| Obligation | Production path | Evidence at baseline | Consequence of failure |
| --- | --- | --- | --- |
| A publication prevents sleep or leaves a call outstanding | `runtime::give` → `tell`, `Marks::take_asleep`, `Duty::park`, `Marks::{try_park,set_token,take_token}` | `watch.rs` proves duty with substitute marks; `runtime_loom` tests production races | A request can strand a worker indefinitely |
| Exactly one queue or hand owns each live runnable until poll or retirement | `push`, `push_woken`, `take_half`, `steal`, `hand_or_keep`, `distribute`, pinned push/pop | Runtime tests; task rights cover poll authority, not location | Lost requests or duplicate execution attempts |
| Free, stocked, reserved and held units sum to capacity; serve eligible waiters in order | `Room::{attempt,refill,settle}`, `State::release`, `Take::leave` and drop | `room_check` and `room_loom` tests | Capacity bypass or starvation under cancellation |
| Each placement charges exactly one destination; no exclusive slot issued twice | `Batch::place`, runtime `place` | `proofs/place.rs` proves choice and saturating update, not reservation | Overcommit if a load estimate is used as a permit |

## Second pass: obligations before implementation

| Property | Production cut | Starting evidence | Failure |
| --- | --- | --- | --- |
| A transfer preserves the multiset of all queues, groups and hands, including refusal | `Queue::take`, `Locked::push_woken`, `place`, `hand_or_keep`, `steal`, `pop` | Placement proved, transfers tested; try vstd iterators with a drain contract | Lose a request or run one candidate twice |
| Unlock of a nonlocal push owes a tell; from an empty observation to take, a sleeping seat is covered through ring selection | `give`, `hand`, `has_work`, `tell`, `Marks::wake`, `find` | SC seat proved, guard and routing tested; try induction across guard and atomic steps | Indefinitely strand queued work |
| Constant capacity and ordered single service across cancellation, stop and restart | `State::serve`, `Take::leave`, `Room::refill`, `Part::clear`, `go_on` | Tested, not proved; try a minimum-entry contract and separate stock-word steps | Bypass a limit or starve the head |

## Park: what one seat guarantees

[The SC induction](../crates/ritsu-core-proto/proofs/token.rs) calls the
[production operations](../crates/ritsu-core-proto/src/token.rs) on a mutable
word per location. In `marks.rs` those words are references to atomics. The
proof supplies sequential swap, strong CAS, load and bit operations, not a
second implementation of the protocol. Start at `arm` or a successful
`sees`. End at the worker's next `take`, including a timeout. Only that
worker parks and takes, and it does not rearm or clear its own bit during
this interval. Other seats have distinct bits.

1. A tell clears the bit and returns a wake obligation exactly when it
   was set. Repeated tells cannot erase the first obligation. Until take,
   a clear bit implies an outstanding call or a pending token.
2. A pending token prevents the park CAS. If the CAS wins, the first set
   requests a ring; subsequent sets coalesce. `no_silent_sleep` shows that
   a waiting worker after a tell has either a call outstanding or a ring
   requested. Take reports precisely a pending notification and resets the
   seat. A request does not imply that the ring has already run.
3. These are inductive steps for arbitrary SC interleavings, not a timing
   guarantee. [Ten controls](../scripts/token-proof.py) break registration,
   claim, observation, CAS, set, ring or consumption. `call_loom` races a
   claimant and an independent notifier with park and checks the ring count
   and event-queue destination. `runtime_loom` exercises publication. Loom
   checks actual SeqCst calls and routing in bounded executions; the relaxed
   pinned hint and the room's Acquire/AcqRel stock operations have no
   weak-memory proof here.

### From an empty observation to a ring

The owner arms before looking. A negative answer under the lock means
that the actual queue, including pinned work and the latest slot, is empty.
A positive hint can only shorten this path. A successful external push or
batch issues one [publication](../crates/ritsu-core-proto/src/publication.rs)
under the guard. Rejection issues none. `after_unlock` consumes the guard
and returns the same destination. The length fits at construction and is
checked again before release, given space for the incoming work.

`token.rs` counts issued and outstanding publications. `begin` establishes
`Flight::valid` at an empty observation. `advance` preserves it across an
arbitrary push, batch, tell, park, call or ring before take. Its hands are
the actual `Queued`, `Wake`, `Ring` and `RingAt` results of the checked
steps; the proof client's vector collects outstanding returns, not copies
of the queue or additional runtime storage. Once any tell completes, the
bit is clear and a call or token covers all publications in that window.
A sleeper after a push therefore has an outstanding tell, a wake in flight,
or a ring requested. The [production routing steps](../crates/ritsu-core-proto/src/sleep.rs)
carry the worker through claim, set and the bed read. Seven more controls
break the unlock destination or one of these steps.

[The duty proof](../crates/ritsu-core-proto/proofs/watch.rs) connects the
guarded queue operations to a separate tracked debt per push. `covered_wait`
combines the wake and ring invariants: while a worker waits with queued
work, there is a tell, a wake, a ring awaiting its address, a ring for this
address or a completed ring. A late ring for a different bed does not pay
this debt. The client calls `Duty::tell` and `Duty::wake`; these use the
proof's tracked SC marks. The executable seat operations are checked
separately against SC words, not substituted for compiler atomics at run
time. [Source checks](../scripts/duty-proof.py) pin the connecting calls,
including the final branch to the event queue or the worker's bell. They
are not a proof of the entire driver. The cuts require the corresponding
worker lock and seat, normal return, and completion of outstanding calls.
Actual signal delivery and progress of the worker are outside the proof.

### Timer registrations and the role

`Duty::park` takes the role before `try_park` and keeps it through token
consumption. The [watch proof](../crates/ritsu-core-proto/proofs/watch.rs)
now checks `Duty::waiter` with an optional tracked borrow of the holder's
`Me`. With a queue place, `read_role` agrees with the shared places inside
the atomic invariant: the role word is exactly that worker plus one. With
no borrow, the read makes no promise about who stays. The wrong subtraction
is rejected by `python3 scripts/duty-proof.py`.

For an uninterrupted wait this gives the callback contract for [timer
coverage](core-timers-proof.md#coverage-through-a-wait). A wake before the
park CAS prevents it; a wake after it owes a ring or coalesces. A delayed
wake can address the old holder, but its successor takes the role **after**
publication and scans anew, even if the worker number repeats. A nonblocking
look does not sleep. With no holder, `used` and `attend` cover the need to
look, not a particular alarm. The lookout below is not a substitute for a
missing wake. The source checks pin the add, retry, fresh scan and fallback
calls; they do not transfer the tracked borrow between proof roots.

## Rest and rescue on the shared event queue

The lookout is not a worker seat. The `asleep` bits cannot count sleepers
for this purpose: a publisher can claim one before the worker sees its
ring. Instead `Asleep::new` enters a separate gate before `Duty::sleep` or
`sleep_at_end`. Their common `deliver` asks `kept` exactly once, after
`leave` but **before** any callback. This ends the interval, including on
an unsuccessful park. Thus collecting at zero intervals cannot steal a
park ring. Other workers can still make nonblocking looks. The worker
watcher, role and token rules above do not change.

[The induction](../crates/ritsu-core-proto/proofs/lookout_park.rs) calls
[the production transitions](../crates/ritsu-core-proto/src/runtime/arming.rs).
Start with no sleepers, no quiet credit and no indefinite wait. For any
number of workers in range and any legal next step:

* An unnotified indefinite wait implies `resting`, which implies quiet
  credit and all workers asleep. Only two all-asleep samples with no
  intervening departure allow rest. Departure erases credit even if the
  worker sleeps again before the next sample.
* The first departure from rest returns a signal obligation. While all
  workers are awake, the lookout is running or limited, or a wake is owed
  or requested. The same gate spans the rest decision through atomic
  unlock-and-wait and the departure through `notify_one`. No second
  departure can see rest cleared before the request. Stop also requests a
  wake, is irreversible and excludes further collection.
* Collection requires zero sleepers and equality of **every** sampled turn.
  This is a decision at a sample, not exclusion of concurrent progress:
  relaxed reads can lag, a counter can wrap, and a worker can return during
  dispatch. There is no lock across user code. The first sample after
  startup or rest is only a baseline.

[Controls](../scripts/lookout-control.sh) break the production contracts.
[Separate Loom and Shuttle schedules](../crates/ritsu-core-proto/tests/lookout_park.rs)
race two departures with registration, including lost signals if the gate
is split. They model wait registration, not the kernel or elapsed time.
The general runtime models still omit this clock thread. Pairing the
adapter calls, locking, sampling and actual notification remain
[assumptions](tcb.md#shared-queue-lookout). Neither a running callback nor
an OS thread is proved to finish within 20 ms.

## Placement: a fresh position in a batch

`place.rs` does not allocate task IDs. Workers can choose the same queue
repeatedly. The slot here is `(group, index)` before the batch is drained.
[Batch::assign](../crates/ritsu-core-proto/src/place.rs) executes the runtime's
choice and append. It updates one estimate with saturation and appends one
task at the old group length, leaving every other group unchanged.
[The induction step](../crates/ritsu-core-proto/proofs/place.rs) preserves any
previously occupied position and separates it from the new one. This holds
even at `u32::MAX` because the estimate is not the index. The caller supplies
one group per length and a valid optional home. The overwrite control in
[place-proof.py](../scripts/place-proof.py) clears a group before insertion.
This is not a proof about registry slots in the shutdown roll or the later
transfer of a drained group.

## Queue ownership

[The checked operations](../crates/ritsu-core-proto/src/runtime/queue.rs)
count occurrences of the runnable itself, not a task ID or a length hint.
The invariant is the sum of movable, pinned and latest-slot multisets plus
all local pinned deques, groups and hands. The roll is a separate set of
references, unchanged by these operations. An enqueue transfers one from
hand to queue, including when it displaces the previous latest wake. Pop
returns one to hand or proves emptiness. Steal and level remove a prefix,
possibly taking the slot too, and haul consumes that vector. Between locks
the caller owns the vector; there is no simultaneous two-lock requirement.

[The clients](../crates/ritsu-core-proto/proofs/queue.rs) compose those
transfers. A refused task remains the same task for the next attempt or
retirement. Refusal of a group leaves its whole vector untouched; keeping
it empties the vector into the owner's deque. The surplus path and the
placement drain partition the old deque. `Batch::scatter` maintains the
sum of the remaining iterator and all groups across `assign`, including
when the length estimates saturate. Other queues are an arbitrary frame.
`lifetime` takes an arbitrary next operation on any two queues, a pinned
deque, group and hand. The result preserves the entire inventory, including
any occurrence handed off to poll or retirement. That last occurrence
joins the immutable part of the frame. Induction from a unique occurrence
rules out both disappearance and a second such handoff before a new wake.
An in-hand occurrence cannot be popped again from a queue. This
is not the separate poll-authority proof, nor a guarantee that a worker
will eventually run a task. Rust moves, faithful lock and seat selection,
valid home indices, representable lengths, normal cursor consumption and
[std operations](tcb.md) are premises. The proof does not check task
creation, user callbacks or destruction. [Controls](../scripts/queue-proof.py)
also verify the optional slot build; the default root verifies FIFO.

### From a queue value to a task allocation

`round_trip` proves that the first pop after one enqueue into a fresh
queue returns the supplied value, for either pin choice and either wake
choice. `lifetime` can now split a steal or level into `Collect` and
`Deliver`: arbitrary intervening moves can leave the vector in the frame.
`haul` appends that exact sequence. During shutdown, `retire_one` gives
priority to the local pop and closes exactly when both sources are empty
and the supplied pinned count is zero. The selected value leaves the
inventory for retirement, not for another pop. Controls discard a stolen
slot or a local candidate, rotate a haul without changing its bag, and
ignore a live pinned owner.

**The end-to-end claim is open.** Room stock counts permits, not queued
futures. The lookout passes a batch of `Waker`s to `task::deliver`, not a
vector of runnables to `haul`. A [direct request](tcb.md#waker-identity-is-not-a-call-receipt)
can coalesce with a previous wake or reach an already finished task.
Neither the request log nor equality of generic queue values proves that
one specific live allocation reaches `Run::run` or `Run::cancel`.

Here are reduced failures with the pinned verifier. Save as `probe.rs`
and run `"$VERUS" probe.rs`, then `"$VERUS" --cfg identity probe.rs`:

```rust
use std::sync::{Arc, atomic::{AtomicU64, Ordering::{Acquire, AcqRel}}};
use vstd::prelude::*;
fn main() {}
verus! {
fn debit() {
    let w = AtomicU64::new(1);
    if w.compare_exchange_weak(1, 0, AcqRel, Acquire).is_ok() {
        let seen = w.fetch_or(0, AcqRel);
        assert(seen == 0);
    }
}
#[cfg(identity)]
fn identity<T>(x: Arc<T>) {
    let y = x.clone();
    let same = Arc::ptr_eq(&x, &y);
    assert(same);
}
}
```

The debit assertion fails without a competitor, even conditional on
success. The identity check rejects `Arc::ptr_eq` as unsupported. The
same diagnostic occurs with `let y = round_trip(x.clone(), false, false);`
in the queue root. Equal contents cannot distinguish two allocations.
For the wake edge, add this function inside the `verus!` block of
`proofs/support/requests.rs` and check the timers root:

```rust
fn target<T: std::task::Wake + Send + Sync + 'static>(x: std::sync::Arc<T>) {
    let _w = Waker::from(x.clone());
}
```

Even with the opaque `Waker` declaration the isolated probe rejects the
undeclared external `Wake` trait. Declaring a trait would not prove the
callback. Missing are a live allocation receipt through clone, type erasure,
wake coalescing, Begin and destruction, and a separate matched grant/return
history through the [stock atomics](#why-the-stock-proof-is-still-open).
These are verifier limits, not runtime counterexamples.

## Shutdown at the park check

`Asleep::ends` uses the [shared phase decision](task-core-shutdown.md#results-and-remaining-checks).
Grace interrupts normal park only for a pending pinned report. Both `Stopping`
and `Ending` prevent normal park. This concerns the decision after observing
the phase, not an already sleeping worker: E2 still unparks every worker.
The lookout stays available through retirement. `scripts/duty-proof.py`
checks the calls connecting the phase decision, refusal and worker loop;
`scripts/closing-proof.py` rejects polling or parking during `Stopping`.

## Room

### Stock and line obligations before the weak-memory check

| Property | Production cut | Starting evidence | If wrong |
| --- | --- | --- | --- |
| Free + low fields + transfers + reservations + held = capacity; `used()` stays in range | `Part::{take,clear}`, `Room::{refill,give_back_at,settle,used}`, `Stock::stop`, `go_on` | Locked debits proved; atomic values tested, not proved. Check the pinned weak RMW contracts first | A caller bypasses a resource limit or drains it permanently |
| A fitting head has a server, even during cancellation | `Take::{poll,leave}`, `Room::{give_back,settle,serve}` | Locked FIFO proved given valid tickets; stop versus return tested | A client can strand other requests despite available units |
| Close hands every registered waiter and observer to notification | `Room::close`, `Closed::poll`, `Later::run` | Tested in part; callback progress assumed | Shutdown can leave a client asleep |

For grants alone, [locked service](../crates/ritsu-core-proto/src/room/line.rs) declines a
new request when closed, when anyone waits or when it does not fit. Each
iteration removes the minimum key, charges the exact request, records its
reservation and appends its waker. It stops at the first request that does
not fit. A [history induction](../crates/ritsu-core-proto/proofs/room.rs)
proves strict key order, correspondence of each output to the original
binding, disjointness from remaining waiters and the sum of debits. Leaving
removes a pending waiter or refunds a served ticket before running that
same loop. It requires the ticket's true size, disjoint sets and space for
the refund. The proof counts wake obligations, not calls into user code.
[Six controls](../scripts/room-proof.py) include a missing refund and an
exact-fit refusal.

The low 31 bits of a part hold stock. A test batch large enough to set
the stop bit broke accounting, even with a single caller. Halving the
maximum was not enough: three callers can miss before any refill takes
the lock. `Room::with_batch` now uses the production ceiling of 32 when
capacity alone does not bound the low field. The automatic batch and the
room's capacity are unchanged. The tests exercise these two cases, not
unbounded concurrent refills or returns.

### Retry admission

`Spawner::retry_seat` is the internal wait for the public adapter at replacement.
It is **not** `wait_for_seat` or the prototype's scope-aware `spawn_wait`.
Those keep FIFO reservations. The first retry caller stops the stock under
its existing lock and checks again. Only runtime seats mix the lines; each
request costs one. When both wait, **alternate per returned seat**, starting
with a grant. A single line does not change the turn. This includes refunds
of uncollected grants and every seat in a stock settlement. Either fixed
priority can starve the other line. One shared arrival order also fails: a
retry can lose to an immediate submission and rearm under its old number
before each return, indefinitely passing the same grant.

A grant spends a seat. A retry removes just its binding. An immediate caller
can still take that seat, even before delivery. While grants wait, the
[room](../crates/ritsu-core-proto/src/room/retry.rs) tracks these free offers
by ticket and binding identity. Grants can spend new returns, not an earlier
offer. A take retires one offer. Cancellation or a panicking callback hands
a still-free offer to the first grant. No user callback runs under the lock.

With one seat there need never be another event. In the [present core](../crates/ritsu/src/runtime/vacancy.rs)
a live but unpolled receiver can leave the next waiter asleep until a new
return, cancellation or close. Retries alone keep that behavior. A **mixed**
notification instead fails if its offer is still outstanding 10 ms after the
wake returns. The process timer then passes it to a grant (immediately if
the timer driver cannot start). The timeout is a grace period, not a measured
poll bound. A slow receiver can lose and rearm. A stale timer keeps no room
alive and cannot spend a new offer. This costs a timer per outstanding mixed
notification, including a later check even if already taken. There is one
initial call per seat at most; a failed attempt, including expiry, can add a
handoff. Without an expiry, a second call after a successful wake could be
forbidden only by accepting that a silent receiver can strand a grant.

Without an outstanding mixed offer, cancellation forwards a selected retry
to the oldest parked ticket. A failed callback advances strictly through the
original cohort, reading current bindings. Both compete for one handoff bit
per binding. A rearm after selection gets a fresh bit. A displaced waker
can release a place synchronously: register first, discard outside the lock,
then check again. If selected in that window, pass the signal even on
success. Close detaches every parked binding; already selected calls are
still due. Fresh tickets fail closed on exhaustion rather than wrap.

Lock acquisitions / user capacity wakes per return with retries alone, by code inspection:

| Uncontended case | Present core | Prototype retry |
| --- | --- | --- |
| No waiter | 0 / 0 | 0 / 0, or 1 / 0 for a stock spill |
| One eligible line, normal delivery | 1 / 1 | 1 / 1 |
| First callback panics, second succeeds | 2 / 2 | 2 / 2 |
| First receiver cancels after delivery, second succeeds | 3 / 2 | 2 / 2 |

These counts include the cancellation, not the retry poll, scheduling,
result delivery or user code. The present core can also take an inbox
lock and wake a parked worker, and offers independently to a pinned line.
The prototype has one global line. A stopped-word settlement may collect
several returns; later empty settlements do not repeat calls. This is not
a timing result. The deferred call and the shared handoff bit cost allocations.

The [room proof](../crates/ritsu-core-proto/proofs/support/retry_wait.rs)
checks [the locked steps](../crates/ritsu-core-proto/src/room/retry_steps.rs)
for registration, replacement, credit, ordered selection, cancellation,
failed delivery and close. A cut composes credit, real FIFO service, retry
selection and a possible debit. Induction over arbitrary finite histories
balances credits against grants and takes, and bounds initial notifications
by returns. Another induction bounds failure chains by the remaining ticket
range even with arbitrary intervening changes.

`contest` checks the production choice, minimum removal, turn change and
exact grant debit or unchanged free count. `overtakes` uses that same
postcondition in an induction over unbounded histories. With `a` older
bindings in the same line, rank is `2a` plus one if the other line has the
turn. Each returned seat while the binding remains parked reduces rank by
at least one. Fresh arrivals cannot raise it. Each older retry rearming can
add two. Thus at most `2(a + r) + 1` seats pass the binding with `r` such
rearms (zero for grants). A head with no returning predecessor loses at most
one turn, even if the other line is refilled before every release. The twelve
retry controls include both fixed priorities, in addition to six FIFO controls.

This bounds **selection**, not successful admission against an unlimited
stream of immediate takes. Even with prompt polls, letting a competitor win
every race can force infinitely many rearms, also with retries alone. Progress
assumes returning holders, eventual lock and callback service, timer delivery
and finite older losses for a retry. Projection of batches and intervening
changes, valid credits, unit grants, non-repeating tickets, range minima,
stock operations, handoff bits, expiry and adapter wiring are not proved.
Loom injects expiry at the callback boundary, not through the timer driver.

### Why the stock proof is still open

Both pinned versions of `std_specs/atomic.rs` lack a value specification
for `AtomicU64`. Even `let w = AtomicU64::new(0); let x = w.fetch_or(0,
AcqRel); assert(x == 0);` fails in a Verus function. The [weak build](memory.md#optional-irc11-run)
does not change that contract. It adds a different type, `PAtomicWeakU64`,
with an `AtomicPointsTo` history and thread views. `fetch_add_wrapping`,
`fetch_or`, `fetch_and` and successful weak CAS have `update_success`
relations. A dense history of RMWs can support a frontier, as in
[worker returns](../crates/verus-memory/irc11/worker_returns.rs). There is
no such permission argument on the production std calls.

Even with a wrapper, the [pinned weak CAS](https://github.com/verus-lang/verus/blob/d2b273e8d5831a607c144597d57e885f8050d34a/source/vstd/atomic_weak.rs#L898-L925)
passes `current` (the expected operand), not `v` from `Err(v)`, to
`update_fail`. `Part::change` retries with `v`. Save as `retry.rs` and run
`"$IRC11_VERUS" retry.rs` with the weak build:

```rust
use vstd::{atomic_weak::PAtomicWeakU64, prelude::*, thread_view::ReleaseViewSeen};
use std::sync::atomic::Ordering::{AcqRel, Acquire};
fn main() {}
verus! {
fn retry() {
    let (word, Tracked(mut pt), Tracked(mut view), _) = PAtomicWeakU64::new(0);
    let tracked rel = ReleaseViewSeen::new();
    let (r, _, _) = word.compare_exchange_weak(0, 1 << 31, AcqRel, Acquire,
        Tracked(&mut view), Tracked(rel), Tracked(&mut pt));
    if let Err(now) = r { assert(now == 0); }
}
}
```

The assertion failed with the pinned `atomic_weak.rs` and `thread_view.rs`
loaded as source under the normal verifier (the three internal macro
attributes on `impl` replaced by `#[verus_verify]`, no contract edits).
This is a contract probe, not a run of the separate weak compiler.
A spurious failure is legal, but no value other than zero exists here.
The postcondition leaves `now` unconstrained. Conversely, on a fresh
`AtomicU64::new(1)`, the same Rust CAS returns `Err(1)`. The wrapper would
require a read of zero from a singleton history containing only one.
This is not just an imprecise overapproximation. The missing failure rule
is an Acquire read of **the returned value** with unchanged history,
allowing equality with the expected value. A failure moves no units;
only a successful CAS authorizes a debit. A stale Acquire load alone
cannot grant one. There is no Relaxed stock load or non-atomic data race
here. Correcting the wrapper alone would not connect its permissions to
std, the lock, tickets or outstanding returns.

### Bounded checks, not the combined theorem

The [cut model](../crates/ritsu-core-proto/src/room/model.rs) reached a
fixed point of 1,575 states with capacity three, batch two, two parts,
one repeating stock caller and two one-shot requests of three and two
in that order.
It checks central + low fields + transfer + served + held at each cut,
including between clears and between restarts. A fitting waiting head
requires a settle on a part with enough units together with central, or a
close draining the line. A grant or close must produce a notification for
each affected ticket. The model uses `Part::take`, `Part::clear`, the line
functions and, on unlocked snapshots, `Room::used`. It models the other
steps, collapses immediate grant and return, and omits empty scans, return
sequence numbers and failed CAS stutters. It is not a weak-memory proof.

[Room Loom](../crates/ritsu-core-proto/tests/room_loom.rs) runs the actual
operations with Loom synchronization. The three-caller tests race a refill
and return with stop, cancellation and refund, and separately race close
with cancellation and a stopped return. They inspect wake counts before
repolling and check the balance after joining. Loom 0.7.3 explored 90,056
and 506 executions respectively, without a permutation, time or preemption
cutoff. Loom reduces equivalent schedules; it does not model every hardware
execution or arbitrary spurious failures.
The native close test also registers a `Closed` observer outside the line.

`used()` is a sample, not an atomic snapshot. A unit taken from an already
sampled part can return to a later one. With capacity `usize::MAX`, adding
the two observations to `usize::MAX - 1` overflowed before saturation.
Subtracting each sample with saturation keeps the result in range without
adding a lock or changing a load. The regression covered 25 Loom executions.
No exact concurrent count is claimed.

```sh
cargo +stable test --locked -p ritsu-core-proto --lib room:: -- --nocapture
cargo +stable test --locked -p ritsu-core-proto --test room_loom --test room_check -- --nocapture
```

Unbounded stock conservation and wake coverage remain open. They require
matched returns, fresh tickets, no carry into the stop bit and, for empty
scan evidence, no return-sequence wrap between observations. Delivery
requires running every returned `Later` and callbacks that finish.

Allocation, standard collections and locks, compiler atomics, advancing
clocks, scheduling, kernel waits, and user poll, wake and destructor behavior
remain [trusted boundaries](tcb.md). No failure or unwind guarantee follows
from these proofs.
