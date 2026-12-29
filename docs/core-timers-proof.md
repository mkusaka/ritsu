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
| Each live due key is delivered once unless cancelled | `take_due`, `cancel`, driver wake batch | Proved to batch insertion under the lock; Loom races fire, renew and reset; callback service assumed | A peer can strand a timeout or amplify work |
| Stale cancellation or renewal cannot affect a replacement | `add`, `renew`, `cancel`, `Sleep::drop` | Proved for issued keys before serial exhaustion; Loom also moves stores | One request can suppress another's wake |
| The alarm covers the earliest live deadline through additions, moves, resets and removals | `publish`, `first`, `Alarm::update`, `Driver::hasten` | Open; `alarm_loom` models the kernel | An earlier timeout can sleep through a later wait |
| Fire in deadline order, then serial order within a store | `take_due` | Proved for the complete locked drain, not between stores | Earlier work can starve behind newer work |
| Count occupied stores, retain no cancelled registrations | `add`, `publish`, `cancel`, `take_due` | Proved for store tokens and logical entries; Loom checks count visibility | Repeated cancellation can exhaust memory or prevent sleep |
| A deadline beyond the clock range neither panics nor fires early | `time::later`, `after_begin`, `take_due` | Tested at normal and near-limit origins; unrepresentable times use a finite fallback | A huge timeout can panic a worker or expire prematurely |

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

Clock
arithmetic, kernel behavior, mutex and atomic visibility, callback delivery
and eventual service need separate evidence. Shutdown `take_all` deliberately
detaches even future registrations and stops maintaining the count.
