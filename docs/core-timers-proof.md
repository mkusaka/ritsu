# Timers of the new core

The unit of delivery is one registration, not a task or a distinct waker.
[Timers](../crates/ritsu-core-proto/src/timers.rs) names it by store and
`(Instant, serial)`. There is no reusable slot or in-place deadline reset.
A moved [sleep](../crates/ritsu-core-proto/src/source.rs) renews the waker
in its original store. A new registration can use another store. Cancellation
cannot recall an already detached waker; the receiving task must recheck time.

## Obligations

| Property | Production operation | Evidence today | If it fails |
| --- | --- | --- | --- |
| Each live due key is delivered once unless cancelled | `take_due`, `cancel`, driver wake batch | Proved from a store cut through guard release to one direct request per position on normal drain; Loom races fire, renew and reset | A peer can strand a timeout or amplify work |
| Stale cancellation or renewal cannot affect a replacement | `add`, `renew`, `cancel`, `Sleep::drop` | Proved for issued keys before serial exhaustion; Loom also moves stores | One request can suppress another's wake |
| The alarm covers the earliest live deadline through additions, moves, resets and removals | `publish`, `first`, `Alarm::update`, `Driver::hasten` | Proved for the sampled stores and requested alarm; Loom races an earlier move with a scan. Concurrent driver service and physical expiry remain open | An earlier timeout can sleep through a later wait |
| Fire in deadline order, then serial order within a store | `take_due` | Proved for the complete locked drain, not between stores | Earlier work can starve behind newer work |
| Count occupied stores, retain no cancelled registrations | `add`, `publish`, `cancel`, `take_due` | Proved for store tokens and logical entries; Loom checks count visibility | Repeated cancellation can exhaust memory or prevent sleep |
| A deadline beyond the clock range neither panics nor fires early | `time::later`, `after_begin`, `take_due` | Proved for checked nanosecond arithmetic and the finite fallback; tested at normal and near-limit origins | A huge timeout can panic a worker or expire prematurely |

## One store

The [root](../crates/ritsu-core-proto/proofs/timers.rs) checks the ordinary
[queue operations](../crates/ritsu-core-proto/src/timers/queue.rs). `new`
establishes `valid`: the tree is well formed, each live serial lies in
`1..=last` and exactly a nonempty store holds a count token. Each add raises
`last`, inserts a fresh pair and publishes the minimum. Renew swaps only a
present value. Cancel removes exactly the named entry if present. Both a
cancel and a drain return the old token only when the tree ends empty.
Cancellation leaves no tombstone. This bounds live registrations, not the
allocator's high-water mark or the capacity of the driver's scratch vector.

`fire` decreases the remaining cardinality. Its ghost log places every removed
key strictly before each survivor and orders the appended wakers by key,
without disturbing the old batch. At exit the survivors are precisely the
future keys. `delivered` gives a unique index for any due key; `race` checks
both lock orders with cancellation, then add, stale renewal and stale cancel.
The proof is per registration even if waker values coincide. A retired key
stays absent through more operations: only add grows the domain and its
serial exceeds every previously issued serial. This needs fewer than 2^64
adds per store over its lifetime, not just a bound on simultaneous timers.

`Instant` is interpreted as an ordered nanosecond value. vstd specifies
`BTreeMap` operations but not `first_entry` or `first_key_value`. The root
implements their standard-library behavior with `keys`, a mutable borrow
and `remove`; production still uses one occupied cursor per pop. Cursor
correspondence, valid store routing, successful allocation and the mutex
contract are trusted. `timers_loom` runs the real cursors, atomics and both
locks of renew with a fixed clock and distinguishable observers.

## From the tree to the alarm

`empty` and `step` establish and preserve the tree, count, retirement and
publication invariants for an arbitrary sequence of successful store operations.
The [publication and scan](../crates/ritsu-core-proto/src/timers/deadline.rs)
use `u64::MAX` only for empty. The largest finite offset is one less. `service`
shows that a registration present at the sample and still live and due at the
lock cannot be skipped, even if other registrations changed in between. The
batch uses the waker at the lock, not one observed before renewal.

`cover` composes the scan loop with the [alarm transition](../crates/ritsu-core-proto/src/sys/alarm/arm.rs).
Every observed live key bounds the cached target from above (times before
runtime start count as start). The code keeps a future alarm no later than the
minimum, or requests a new one. A new relative wait is at least 1 ns, even
for an overdue key, and at most one day. The cache records the capped target.
The long-wait test requests 86,400, 86,400 and 1 seconds; the cancellation
test still needs one call for three successive deadlines. Cancellation may
leave an unnecessarily early alarm. The tree, not that alarm, decides expiry.

The proof interprets the writer's SeqCst accesses with vstd's `PAtomicU64`
and a tracked permission belonging to that slot. The scan reads each index
once. Its inputs are the answers of those loads, **not** an atomic snapshot.
An addition to an already sampled store can require another scan. For a new
store minimum, `needs_hasten` verifies the driver's comparison with the scan
result, including equality and an empty scan. This is a local decision, not
proof that an outstanding wait covers the live minimum. `alarm_loom`
checks the real scan, alarm lock and earlier cross-store reset together.

## Range and limits

[Deadline construction](../crates/ritsu-core-proto/src/time/range.rs) preserves
every representable sum. On overflow it uses the existing 100-year fallback;
if that also overflows, the search maintains a representable lower endpoint
and an unrepresentable upper endpoint until they are 1 ns apart. `far`
composes construction, registration, drain and cancellation. Before the chosen
time, not even a saturated hint can fire the key. This is **not** an infinite
sleep: at the last representable instant a later finite instant is impossible.
The clock adapter assumes exact nanosecond differences, checked addition and
monotonic time. The machine tests use real `Instant` arithmetic.

## From a due position to a request

[detach](../crates/ritsu-core-proto/src/timers/detach.rs) owns the store
guard. Its contract preserves the call log and gives `cut`, the exact prefix
and future-only remainder from `fire`. Rust releases the guard at return.
`dispatch` composes that step with the [production scratch drain](../crates/ritsu-core-proto/src/task/requests.rs).
The loop maintains `calls + remaining == incoming_calls + input`. Only the
[one-line wake boundary](tcb.md#waker-identity-is-not-a-call-receipt) earns a
request. The vector ends empty; its capacity stays with the driver.

`receipts` works at any store cut, not just the last. Later appends preserve
the incoming prefix. Each due key has one index `i` in its store's ordered
keys and one call at `incoming_calls.len() + base.len() + i`. The base may
already contain socket events and other stores. Equal targets cannot share
positions. This counts direct requests on normal return, not polls.

## Open connections and next checks

- **Service and counts.** The proof composes the two production steps, not
  the outer traversal of stores or the decision to run the drain. Connect
  each returned token to `Duty::remove`, including reentrancy and unwinding. Progress requires advancing time, queue
  service, fair scheduling and terminating callbacks. Shutdown `take_all`
  deliberately detaches future registrations and stops maintaining the count.
- **Concurrent alarm coverage.** Native atomic specifications do not relate a
  load to a prior store. Connect the writer permission and per-index samples
  to an atomic invariant shared with the driver's waiter publication and
  `hasten` retry. A request is not a wall-clock guarantee: the Linux call uses
  a relative duration after sampling time; other backends can unpark instead.
  Kernel scheduling and delivery remain assumptions. Store order does not
  give a globally sorted batch.
- **Exhaustion.** Without `last < u64::MAX` the increment fails overflow
  verification. There is no error return from `Timers::add`; supporting
  longer histories needs a policy for refusing admission or changing identity,
  not a proof that wrapping is fresh. The bound on retained entries does not
  cap user-created live timers, simultaneous calls in flight or allocator bytes.

## Reproduction

`python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/timers.rs`
checks the root in `library-proofs`. `bash scripts/timer-control.sh` runs the
26 production-text controls also reached by `io-controls`. Six break wake
delivery: drop, omission, lost deferred call, duplicate, exchanged targets
and draining while the guard is live. The controls require the
specific failed clause, including skipped ties, lost pushes, stale renewals,
wrong removals, leaked counts, late or disarmed alarms and range truncation.
Run `cargo +stable test --locked -p ritsu-core-proto --test timers_loom --test alarm_loom`
for bounded schedules. Neither Loom nor these proofs measure speed.
