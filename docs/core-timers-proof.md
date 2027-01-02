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
| The alarm covers the earliest live deadline through additions, moves, resets and removals | `publish`, `first`, `Alarm::update`, `deadline::hasten` | SC induction from each load to a target or outstanding request; the projected driver links the role and recheck to the actual decisions. Loom and native tests force a split scan. Physical expiry remains open | An earlier timeout can sleep through a later wait |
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

### Why every new store minimum checks the waiter

A waiter reads A empty. A worker inserts A at 2 and sees B at 1. B is
cancelled before the waiter reads it. Neither scan supplies the waiter a
deadline. Even one store suffices if the new key exceeds the largest finite
offset: the store's own hint is earlier than the key. Neither hint is proof
of an armed alarm. `registration_during_scan` failed on both the Loom alarm
and the native token path before the change. A second native test exercises
saturation where the instant exists.

After publishing, [hasten](../crates/ritsu-core-proto/src/timers/deadline.rs)
selects the other worker holding the role, if any. A movable alarm scans
again under its lock, including when another update has just expired. Other
queues request a token. A later holder scans after taking the role. No
comparison uses another store to suppress a request. A non-first insertion
cannot advance its store. Cancelling the head can expose it, but does not
move the deadline earlier or recall the head's outstanding request.

### Coverage through a wait

Fix any queue wait and any store. The holder publishes the role before
looking. Before this store's load it still owes a look. From that load:

1. `sample` reads the publication permission. `Window` records the word,
   the last serial issued and an empty map of requests since the sample.
2. `step` calls the locked production operations. Unless `add` returns
   first, the new word is no smaller. This includes renewal, cancellation,
   drain, equal deadlines, and saturation. `advance` puts each first result
   in the map at its fresh serial, even if the word did not change. Moving
   or resetting a sleep is renewal or removal and a new add, not a hidden
   key change. No removal pays for a retry.
3. `route` can select any such entry for the role read. With the [same
   holder](core-park-proof.md#timer-registrations-and-the-role), the actual
   `hasten` result names that worker. A sleeping worker is not executing the
   add. Entries awaiting the read and entries directed to the holder both
   survive further store steps.
4. `live` combines the window with `first` on the whole vector, and `cover`
   for movable alarms. For **each live key**, even one absent at the load,
   either the requested target is no later (relative to runtime start), or
   there is a particular first result after the load awaiting the role read
   or addressed to this worker. This is induction over arbitrary histories
   up to the serial bound, not enumeration of short races.

The driver must turn that result into a fresh locked scan or a pending wake.
While the lock holder scans it is awake and owes the update. Each new scan
starts new windows, so even a late update replacing an expired timer must
cover the then-live keys or leave newer requests. A token ends the quiet
wait; another park needs another scan. The request map is a proof device,
not a runtime queue. The [adapter assumptions](tcb.md#timer-coverage) are
needed to interpret its entries as outstanding work, not completed calls.

### Linking the native call sites

`python3 scripts/premise-links.py timers` projects the actual store selector,
publication constructor, `take_due` iteration, minimum scan, role decode,
registration tail and alarm update. The add uses the chosen worker store or
the outside store, returns its index, and supplies that same store's slot to
the checked `Waiting::add` cut. For each finite due sample the drain checks
the corresponding locked store and the same publication slot; its receipt
records a visit, not a delivered waker or an emptied store.

The driver takes the *returned store-minimum* flag, reads the actual role
word and, for a foreign waiter, either rescans its own timer array in the
alarm update or requests that waiter's token. The process/owned path with
no bells requests a queue notification for an outside first insertion.
The alarm update's source order checks that the scan is inside the lock;
Verus checks the target against that scan using the real `arm::update`.
The kqueue refusal is checked separately. Decision 0337's old global-hint
suppression is a negative control: another store's earlier hint cannot
justify skipping this store's waiter check. Other controls bind each touched
slot, role, fresh scan, and fallback token to their actual selections.

The projection gives each guard its own modeled store identity and treats
normal mutex acquisition as an exclusive borrow. It relies on the separate
locked insertion/detach proofs for the operation results. The proof does not
show that the native load sees the latest wall-clock state, that an old
waiter still holds the role, or that a physical timer fires or token arrives.
The first result remains a reason to recheck, not a receipt for service.

### Serial reply counts

Prefer coverage first, then fewer calls, wakes and atomic operations, then
less state. An alternative for a fixed wait is to publish the first target,
scan again, wait for the earlier answer and clear the target before leaving
the role. A new minimum reads that target after publishing its own word.
In SC order, either the second scan sees the publication or the adder sees
the target (or a reset requiring a check). Publishing without the second
scan can miss an insertion between the first read and publication when the
adder still sees an old bound. A target retained across roles or a movable
alarm reset would need its own validity argument.

One count run per arm, stable 1.101.0, macOS, two workers. In
`socket_reply_counts_after_idle` poll a 30-second sleep to Pending after
each one-byte read, keep it through the echo write and drop it. Difference
of `counts()` over 1,000 checked serial replies. Temporary per-worker
`metrics::add` sites counted queue waits (including looks), notifications,
store reads, publication loads/stores, waiter reads, notify swaps, bed reads
and target accesses. These are selected operations on registered threads,
not all system calls or all atomics. No timing inference.

| Policy | Wait / notify calls | Event / spare / timer wakes | Slot reads / publication ops | Role reads / notify swaps / bed reads | Target ops |
| --- | --- | --- | --- | --- | --- |
| Compare stores | 4,227 / 2,282 | 1,944 / 2,244 / 0 | 34,347 / 4,000 | 1,000 / 751 / 2,282 | 0 |
| Publish target and rescan | 4,068 / 2,170 | 1,897 / 2,102 / 0 | 36,438 / 4,000 | 999 / 584 / 2,170 | 5,992 |
| Each store minimum | 3,709 / 1,886 | 1,890 / 1,763 / 0 | 25,326 / 4,000 | 1,000 / 369 / 1,886 | 0 |

Scheduling changes the totals. The deterministic difference from the old
path here is 1,000 fewer three-word registration scans. The handshake saved
one role read in its run but required another shared word and scans. With
many overlapping timeouts, more token wakes are possible on fixed waits;
Linux can retain an earlier alarm without another timer call. Reconsider
only with evidence from that workload.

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

Outside the lookout gate, [detach](../crates/ritsu-core-proto/src/timers/detach.rs) owns the store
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

Under the gate `take_batch` uses `fire_prefix` directly. It appends at most
32 positions **per store**, preserving order, the next published minimum and
the token for a nonempty remainder. Only a short prefix or the uncapped call
(`limit == 0`) promises a future-only remainder. The full-cut `dispatch` and
`receipts` argument above does not prove eventual delivery across these cuts.
[The gate schedules](sleep-gate.md#alarm-coverage) check the boundary separately.

## Open connections and next checks

- **Service and counts.** The proof composes the two production steps, not
  the outer traversal of stores or the decision to run the drain. Connect
  each returned token to `Duty::remove`, including reentrancy and unwinding. Progress requires advancing time, queue
  service, fair scheduling and terminating callbacks. Shutdown `take_all`
  deliberately detaches future registrations and stops maintaining the count.
- **Native connection.** With just `let a = AtomicU64::new(u64::MAX);`
  followed by `a.store(2, SeqCst); assert(a.load(SeqCst) == 2);`, Verus fails
  the assertion even without another thread. The tracked read above works;
  a common invariant still has to connect the actual writer, scan loads,
  role lifetime and discharge at the wake or next scan. Source checks are
  not that proof. A request is not a wall-clock guarantee: the Linux call uses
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
checks the queue, clock and delivery obligations in `library-proofs`. `bash scripts/timer-control.sh` runs the
28 production-text controls also reached by `io-controls`. Six break wake
delivery: drop, omission, lost deferred call, duplicate, exchanged targets
and draining while the guard is live. The controls require the
specific failed clause, including the old comparison, a skipped fresh scan,
the wrong role, lost pushes, stale renewals, wrong removals, leaked counts,
late or disarmed alarms and range truncation.
Run `cargo +stable test --locked -p ritsu-core-proto --test timers_loom --test alarm_loom`
for bounded schedules. Neither Loom nor these proofs measure speed.
