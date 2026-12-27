# Native waiters and owned permits

The [primitives](../crates/ritsu/src/primitives.rs) module accepts any Rust
waker. It needs no executor or background thread. The public `sync` module now re-exports
the native semaphore, waiter and channel implementations. Callers requiring
the former adapter's concrete type can depend directly on async-lock or
async-channel, for example `async_lock::Mutex`. The native API supports the
operations listed here. It does not implement every adapter extension.

| Operation | Subscription | Signal retained without a waiter | Cancellation |
| --- | --- | --- | --- |
| AtomicWaker::register | Replace the sole observer | None | take removes the current registration |
| WaitQueue::register | At call time | None | Unregister the listener or discard its selected edge |
| Event::listen | At call time | None | Unregister one listener |
| Notify::notified | First pending poll | One coalesced signal | Forward a selected signal or merge with a buffered signal |
| Semaphore::acquire | First pending poll | All available credits | Remove an unselected waiter or return the grant |
| Parker::park | Blocking call on one consumer | One coalesced signal | The claim or final swap consumes a signal |

Event broadcasts detach the inline listener and the overflow map under the mutex.
A subscription created during callback execution belongs to the next batch.
CancellationToken combines a map-only queue with a sticky atomic flag. It subscribes
before rechecking the flag, covering cancellation between the initial check
and the subscription. Mailbox readers and writers similarly recheck their
condition after subscribing.

Notify and Semaphore use the same internal FIFO wait queue. Monotone
128-bit tickets index an ordered map, with logarithmic registration and
removal. A ticket is never reused. Identity exhaustion panics before wrapping.
A pending poll replaces the previous waker. Granting removes the oldest ticket
under the mutex. A future whose ticket has disappeared exclusively owns the
grant, even if its callback has yet to run. A concurrent new caller cannot
steal that grant. Waker clone, wake and destruction occur outside the mutex.
The callbacks are assumed to complete normally. Progress requires polling
or dropping selected waiters. Exhaustion postpones taking a free credit.
It does not skip registration or replacement of the observer on a blocked
poll. A selected waiter already owns its grant and completes even when
the budget is exhausted. Cancelling it before observation transfers or
returns the same credit.

The [credit client](../crates/ritsu/proofs/credit.rs) composes the
production `needs_budget` test with the admission proof for the locked
retry. Deferral returns the unused observer with the map, next ticket,
free count and live rights unchanged. [Loom](../crates/ritsu/loom/tests/credit.rs)
races a release against this retry, then checks both returning an observed
credit and cancelling the refreshed waiter.
[Source checks](../scripts/fair-queue.py) check the first lookup, the
decision after cloning and the unlock before waking. The thread-local
accounting and the callbacks remain outside this proof.

Priority channels and the bounded mailbox check the budget before
attempting the operation. They charge completion before notifying peers,
because a wake can poll other work synchronously. A blocked attempt leaves
the budget for a ready sibling. Nonblocking calls remain unmetered.

[Ownership progress](../crates/verus-async/temporal/ownership.rs) checks both
admission branches. Deferring a fresh take preserves every enrolled waiter's
position. Selection still implies completion on the next poll, including
a poll at zero budget. This preserves the conditional FIFO proof for queued
tickets. It gives no service guarantee for fresh callers that are always
polled without budget. The [budget proof](../crates/verus-async/proofs/budget.rs)
bounds charged completions in a finite poll trace, including reentrant calls
that see the updated balance. Blocked probes can occur without a charge.
The trace excludes unmetered calls and delivery of existing reservations.

## Verification boundary

The semaphore invariant is `free + reserved + owned = capacity`. Reserved
counts removed tickets awaiting observation or redelivery. The
[permit proof](../crates/ritsu/proofs/permits.rs) checks the production
`release_credit` decision and verifies conservation on observation,
permit return and cancellation of a selected waiter. Returning one credit
implies free is strictly below the machine maximum, even at maximum capacity.
Notify also uses the decision after checking for a buffered signal, but
the fixed-capacity invariant applies only to the semaphore.

The count proof uses the [holder client](../crates/ritsu/proofs/holders.rs)
to derive counts for concrete handle registries. The [map client](../crates/ritsu/proofs/credit.rs) below
proves persistence of zero free credits while waiters exist. Rust destruction,
lock synchronization and notification delivery remain open. The
[tests](../crates/ritsu/tests/primitives.rs) exercise replacement, withdrawal,
FIFO handoff, callback reentry, capacity boundaries and racing cancellation.

```sh
.tools/verus-x86-linux/verus crates/ritsu/proofs/permits.rs
cargo +stable nextest run --locked -p ritsu --test primitives --test sync --test mailbox
```

## Waiter and lock contracts

[AtomicWaker](../crates/ritsu/src/primitives/registration.rs) uses a mutex
to linearize replacement and removal. It executes the same observer
operations as the [one-shot witness](e2e.md). Register before checking
a sticky predicate. A concurrent notification takes the latest registration
or the observer sees the published state. WaitQueue selects the oldest
subscription or all subscribers. Its signals are edges, so use Notify for
buffered grants. The Linux readiness driver isolates individual panicking
wake callbacks. General-purpose callbacks must return normally.

[Mutex and RwLock](../crates/ritsu/src/sync/locks.rs) do not hold a
blocking OS guard across a cooperative suspension. Mutex moves a
pointer to the [boxed value](#mutex-value-storage) into its guard and
restores it before waking the next waiter. The value keeps its address. The uncontended path uses two short
standard mutex regions, with registration moved off the fast path.
Contended grants follow registration order. A cancelled selected waiter
forwards the reservation to the oldest remaining waiter. Dropping an
unselected waiter removes only its ticket.

RwLock serializes admission using the native FIFO semaphore. Each reader
owns a private Arc clone. A writer holds the turnstile while draining
older readers. Later readers cannot bypass it. The writer takes the value
only at recorded count one and uses Arc::get_mut for mutation. Cancelling
a waiting writer returns the turnstile. Recursive acquisition and upgrades
are unsupported. Forgetting a guard can block progress. Both lock types
require guard destruction and eventual service of selected callers.
The reusable barrier withdraws an arrival on cancellation only if the
same generation is still open.

## Channels and integration

[Channels](../crates/ritsu/src/channel.rs) implement SPSC, MPSC and MPMC
over one FIFO. The single-end wrappers do not implement Clone and require
exclusive access for sending or receiving. The MPMC endpoints are cloneable.
Each topology offers bounded and unbounded constructors. Bounded capacities
range from one through usize::MAX minus one. Unbounded storage is limited
by address space. There is no rendezvous mode.

- Send linearizes at push under the state mutex. Delivery removes the
  oldest accepted item. Producers can race, so FIFO refers to commit order.
- Try errors preserve the value on full or closed. Dropping a pending
  send drops its value. A pending receive has consumed nothing. Both async
  operations check the cooperative budget before granting a turn. Pending
  registrations refresh the current observer without spending a unit.
- Explicit close or final sender drop rejects further sends and allows
  draining. Final receiver drop discards the remaining items outside the
  lock. Dedicated workers use recv_blocking. Cooperative tasks use recv.
- Async waiters recheck readiness and register under the same mutex.
  Each push selects one waiting reader. A pop from a full queue starts
  a writer retry chain. Each writer resuming after a wait selects the
  next writer if space remains after commit. This avoids waking many
  producers while one is already refilling the queue. Service requires
  the selected future to be polled or dropped. A spurious repoll replaces
  its waker in place. If a selected waiter cancels while the condition is
  still true, it forwards a retry to its successor. Close selects everyone.
  Selection grants a retry only. Concurrent retries can race with new
  callers, so a slow waiter can still starve.
- The file drivers use the same channel, including blocking receive and
  terminal inbox draining. The counter example exercises async backpressure.

## Evidence by component

| Component | Executable and model evidence | Boundary and remaining checks |
| --- | --- | --- |
| AtomicWaker | [Per-registration service](../crates/verus-async/temporal/observer.rs), replacement and take. Loom covers register versus publish and detached callback races | Single observer, lock service, callback identity and completion assumed |
| WaitQueue, Notify | [Listener rights](../crates/verus-async/temporal/listener.rs), [grant forwarding](../crates/ritsu/proofs/notify.rs) and conditional FIFO service | Future fields must carry the assigned key and selected callbacks must complete |
| Event, Parker | Batch detachment and [Parker timeout and publication progress](../crates/verus-async/temporal/parker.rs) | Condvar return, OS scheduling and callback dispatch |
| Mutex | [Payload reservation and return](../crates/ritsu/proofs/mutex.rs), conditional FIFO service | Rust guard lifetime, destructor invocation and lock service |
| RwLock | Linear payload, [writer drain](../crates/verus-async/temporal/drain.rs) and delayed reports | Arc implementation, reader release and gate service |
| Semaphore | Live-key [credit conservation](../crates/ritsu/proofs/credit.rs), [conditional service](../crates/verus-async/temporal/ownership.rs) and Loom cancellation versus grant | Correct mapping from futures to keys, eventual return and callback service |
| SPSC, MPSC, MPMC | [Physical retry coverage](../crates/ritsu/proofs/delivery.rs), [arbitrary finite endpoint histories](../crates/ritsu/proofs/endpoints.rs) and Loom last-drop races | Arc, Drop, synchronization, wrapper projections and finite interference |
| Barrier | Live arrival count, detach, reuse and withdrawal | Eventual arrival and callback delivery assumed |

Run `bash scripts/sync-control.sh` to reject over-capacity commits, a
writer entering alongside a reader and failure to forward a selected grant.
[Native tests](../crates/ritsu/tests/native_sync.rs) cover all topologies.
[Loom](../crates/ritsu/loom/tests/native_sync.rs) checks shared transition
bodies with modeled synchronization, including two concurrent producers
racing close. It does not execute all async wrappers. No new unsafe code
is required. Rust standard library synchronization, Arc, collections and
waker callbacks remain trusted.

## Comparison

Run `cargo +stable run --manifest-path perf/Cargo.toml --locked --release --bin sync`.
[Raw samples](../perf/sync.csv) use rustc 1.101.0 on Linux x86_64 AMD EPYC
9V74. Each sample executes 100,000 immediate operations with the same local
driver. Alternate engine order, discard round zero and report the median
and range of seven samples in milliseconds.

| Operation | Ritsu | async-lock or async-channel |
| --- | ---: | ---: |
| Mutex write then read | 1.001 (0.984–1.063) | 1.099 (1.085–1.239) |
| RwLock write then read | 5.866 (5.843–5.933) | 5.882 (5.858–5.898) |
| Acquire and drop owned permit | 1.339 (1.336–1.357) | 1.967 (1.953–1.978) |
| Try send then receive | 1.114 (1.112–1.127) | 2.555 (2.545–2.585) |
| Async send then receive | 1.667 (1.648–1.692) | 3.373 (3.343–4.145) |

The channel cases use a capacity of 64 and one producer and consumer using
MPMC endpoints. These medians do not characterize contention.

## Channel contention

Run `cargo +stable run --manifest-path perf/Cargo.toml --locked --release --bin contended`.
Four producer threads each send 25,000 sequence-numbered items to a single
receiver, using capacity 64 and one LocalExecutor per thread on both sides
of the comparison. Timing includes the start barrier, cooperative checkpoints
in native channels and per-producer FIFO assertions. Thread setup and joining
are excluded. As above, discard round zero and alternate order.

| Implementation | Median and range in ms | async-channel in the same run |
| --- | ---: | ---: |
| [Initial broadcast](../perf/contended-broadcast.csv) | 874.277 (86.885–1159.006) | 140.959 (47.373–158.177) |
| [Targeted retries](../perf/contended-targeted.csv) | 452.654 (400.898–527.307) | 118.898 (78.342–231.941) |
| [Chained writer retries](../perf/contended.csv) | 66.588 (41.736–93.625) | 96.184 (50.657–184.301) |

The service witness verifies filling a partially drained bounded FIFO under
serial service without interference. Loom checks the second pop racing the
first writer. Cancellation forwarding is exercised in the runtime tests.
The sample ranges overlap. Host variability is substantial.
Profile queue lock contention, wake frequency, allocator traffic and tail latency
on a dedicated machine before selecting a replacement for high fan-in use.

## Executable waiter storage

The [ticket operations](../crates/ritsu/src/primitives/wait_steps.rs) are
used by the event queue, semaphore, Notify, Mutex and all channel topologies.
The Verus client uses the standard vstd BTreeMap specifications for u128
keys and leaves the element generic. No project axiom or external body is
needed. The map must be well formed, all keys must precede the next ticket
and the ticket counter must have room for a successor on registration.

- Registration increases the counter and cannot overwrite another waiter.
- Refresh preserves the domain and returns the old observer or the unused
  replacement. Callers drop either value after unlocking.
- Withdrawal removes only its argument. Selection reads the first key
  then withdraws under the same lock. The ordered iterator specification
  establishes minimality for any queue size, including holes.
- Detachment moves the entire map into a private batch. The monotone
  counter remains live. A stale cancellation cannot affect a new arrival.

A two-waiter executable composition checks both orders between a release
and a withdrawal after waker replacement. A second witness checks a
broadcast followed by registration and stale withdrawal. The
[Loom client](../crates/ritsu/loom/tests/wait_map.rs) exercises those map
bodies under modeled locks. The runtime suite exercises 257 subscriptions
with holes and a destructor reentering selection. The proof stops at the
map boundary. It assumes serialized calls, distinct live waiter identities,
normal callback completion and the standard collection contracts. The
conditional FIFO progress proof still requires release, withdrawal and
repoll fairness. It does not prove scheduler fairness for these futures.

Run the sync and contended comparisons above with the same host and build
settings. The [updated sync samples](../perf/wait-sync.csv) yielded median
times of 1.124 versus 1.144 ms for Mutex, 6.199 versus 6.376 ms for RwLock,
1.416 versus 2.096 ms for owned credits and 1.748 versus 3.556 ms for async
channel transfer. Four consecutive [contention runs](../perf/wait-map.csv)
discarded each round zero, retaining 28 samples per engine. Pooled medians
were 94.871 ms native and 96.622 ms for async-channel. Ranges overlapped
at 39.082–179.814 and 24.704–205.095 ms respectively. The native median
was higher in three individual runs. No stable advantage is established.

## Versioned notifications (P1)

Use `ritsu::primitives::VersionedEvent` when a consumer needs to detect
changes since its last observation. Use a channel if every update matters.
An event retains only the current revision. A new subscription starts
caught up. Cloning a listener copies its own cursor. Producer clones share
the event, and dropping the last producer closes it.

```rust
let event = ritsu::primitives::VersionedEvent::new();
let mut cursor = event.subscribe();
assert_eq!(event.notify(), Some(1));
assert_eq!(event.notify(), Some(2));
event.close();
let ex = ritsu::LocalExecutor::new();
assert_eq!(ex.run_until(cursor.changed()), Some(2));
assert_eq!(ex.run_until(cursor.changed()), None);
```

The state mutex serializes publication and observation. A listener
subscribes to the broadcast before its second check. Notifications racing
the first check therefore change the revision, select the registration,
or both. A cancelled pending future leaves its cursor unchanged. A late
wake can cause a harmless recheck. Closure drains the newest unseen
revision before returning None. Publishing u64::MAX closes atomically,
preventing wraparound. Callbacks run outside both locks.

The [Verus client](../crates/ritsu/proofs/versioned.rs) verifies the
production publication and observation bodies and a coalescing trace
through terminal drain. The [Loom model](../crates/ritsu/loom/tests/wait_map.rs)
checks the two-lock registration race for both notification and closure.
The [runtime tests](../crates/ritsu/tests/versioned.rs) exercise cancellation,
callback reentry, concurrent publication and final publisher drop. The
sync mutation check rejects publication of the maximum revision without
closure.

The [temporal client](../crates/verus-async/temporal/version_progress.rs)
uses production revision updates and inline queue operations to project
the first check, enrollment, recheck, poll, detach and cancellation.
Publication or closure leaves a durable reason to complete. A delayed
earlier broadcast can detach between checks or before installing a waker.
After publication, a rank of at most four effective turns reaches completion
even under repeated updates. This assumes a non-cancelled call after
budget admission, fair detachment when asleep and fair consumer turns
otherwise. Cancellation is a separate safety case preserving the cursor.
Mapping Rust async suspension points and real callback delivery into these
steps, scheduler fairness, Arc and lock semantics remain trusted.
The group comparison below measures immediate polling against Tokio watch.

## Channel retry coverage

The [inductive client](../crates/ritsu/proofs/retry.rs) checks open queues
of arbitrary occupancy against the shared B-tree operations. A retry is an
outstanding opportunity to recheck the condition. It stays outstanding
from selection through wake delivery and the following attempt. It never
reserves a message or a slot.

- If blocked writers remain while space is available, at least one writer
  retry is outstanding. A newcomer can fill the last slot. A later pop
  from full restarts service.
- If blocked readers remain, each buffered message is covered by at least
  one outstanding reader retry. An unrelated successful receive can leave
  more retries than messages.
- Withdrawal of a queued ticket transfers no opportunity. Cancelling a
  selected operation forwards a retry when the condition still holds.
  Closing detaches all registrations, making the open-queue premises
  unnecessary.

The proof checks local preservation through registration, payload count
changes, withdrawal and closure. It assumes accurate occupancy, serialized
cuts and an exact correspondence between live selected futures and the
ghost retry count. Re-registering on a blocked condition needs no lower
bound on prior retries. The coupling to arbitrary Rust future lifetimes,
eventual callback delivery and individual starvation freedom remain open.
The [Loom races](../crates/ritsu/loom/tests/retry.rs) use the FIFO and
map bodies with three waiters, cancelling one while a newcomer competes
with two queue operations.

## Physical ticket rank and cancellation rights

The [grant client](../crates/ritsu/proofs/grant.rs) projects the
production ordered map to the queued rank used in
[permit progress](../crates/verus-async/temporal/permit.rs). Rank counts
keys smaller than the tracked ticket. A new arrival and waker replacement
preserve rank. A predecessor withdrawal decreases it by one, withdrawal
behind the target preserves it, and service either removes one predecessor
or selects the target at zero. A selected ticket stays absent even if a
new waiter arrives before its observer polls. The finite service bound
counts selections, independent of thread timing.

Both Mutex and Semaphore, including Notify, execute the same subscribe
and abandon bodies. Abandon takes the right from the future's Option.
A removed key returns the old observer. An absent live key transfers
the selected grant. A second abandonment cannot forward another grant.
A mutation reading the ticket without consuming it failed the final
ticket postcondition. The client verified 20 items including imports.

Conditional service assumes the tracked future remains live, no ticket
wrap, serialized queue mutations, normal callbacks, eventual service
while waiting and repoll after selection. A held permit can delay service
forever. The queue argument applies to FIFO grants. A channel retry is
not an exclusive grant and can lose to a new producer. The temporal client now checks
executable queue projections as well. Establishing that each lock,
destructor and callback execution refines these transitions is still open.
[Loom](../crates/ritsu/loom/tests/wait_map.rs) exercises cancellation,
selection and a late arrival with the shared registration bodies.
[The runtime test](../crates/ritsu/tests/primitives.rs) repeatedly adds
new contenders and cancels selected and pending acquisitions.

## Thread parking and waiter cost

One mutable Parker owns consumption. Unparker clones can publish in
parallel. A release swap always writes SIGNAL, including merged wakes.
An acquire subtraction takes a buffered token without locking, or
registers WAITING by wrapping zero. On the slow path, only a producer
that replaced WAITING takes the sleeping mutex to notify. The consumer
rechecks under that mutex before sleeping. A delayed notification can
therefore cause a spurious return, but cannot create a token. Timeout
and wake race at the final acquire swap. A later wake stays buffered.

The [Parker client](../crates/ritsu/proofs/parker.rs) checks arbitrary
finite SC histories with a vstd atomic permission and the production
decision bodies. It proves token conservation after merging, single
consumption, correct notification obligation and no unsignaled success.
Changing WAITING to 2 breaks the loop invariant. The client does not
model OS scheduling, clocks, spurious returns or weak memory.
[Loom](../crates/ritsu/loom/tests/parker.rs) executes the shared park
loop and tests publication, coalescing and timeout cuts. The actual
timed wait and repeated ping-pong run in [native and Miri tests](../crates/ritsu/tests/parker.rs).

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin waiters`.
The [original sample](../perf/waiters-before.csv) and [retest](../perf/waiters.csv)
alternate order, discard warmup round zero and measure twelve rounds.
Medians below are milliseconds for 50,000 listeners or wake pairs,
including readiness checks. Allocation counts are per timed batch.

| Operation | Ritsu before | Ritsu after | Reference after | Allocations after, Ritsu / reference |
| --- | ---: | ---: | ---: | ---: |
| AtomicWaker register and wake | 0.783 | 0.774 | atomic-waker 0.797 | 0 / 0 |
| WaitQueue single handoff | 4.500 | 4.472 | event-listener 3.490 | 1 / 50,001 |
| Notify registered handoff | 4.201 | 4.212 | event-listener 3.420 | 1 / 50,000 |
| Event broadcast in groups of eight | 4.181 | 4.221 | event-listener 3.104 | 6,250 / 50,000 |
| Unpark before park | 4.040 | 0.222 | parking 0.221 | 0 / 0 |

These are immediate single-thread operations with allocation counters.
The event-listener rows use owned listeners and measure matching
registered handoffs only. Empty-queue behavior and cancellation contracts
differ. This sample predates the inline queue below.
Sleeping, contention and executor scheduling need separate measurements.

## Inline Event and WaitQueue registration

The [shared operations](../crates/ritsu/src/primitives/inline_event_steps.rs)
store one entry in the queue itself. A registration takes this slot only
if the tree is empty too. This matters when an earlier cancellation left a
hole before older subscriptions. Detach moves both parts out under the
lock. The protected driver visits each observer with separate panic
isolation even when the head callback fails. Event-backed consumers include
VersionedEvent, Phaser, mailboxes, fanout and priority channels, retirement
listeners and I/O overflow listeners. Semaphore, Notify, Mutex, cancellation,
manual reset, barriers, condition variables, channel retry queues and the
buffer pool continue to use the map-only ticket queue.

[Verus](../crates/ritsu/proofs/inline_event.rs) projects the two physical
parts to one map, proves the head precedes every overflow key and checks
identity, withdrawal, replacement, selection and detach. Three tracked
pointer permissions check reclamation through replacement, selection or
cancellation, then stale withdrawal after reentry. The [progress proof](../crates/verus-async/temporal/listener.rs)
uses this projection with the existing fair service and repoll premises.
[Loom](../crates/ritsu/loom/tests/wait_map.rs) races cancellation against
selection and refresh against detach followed by immediate reuse.

Run the release binaries `waiters` and `groups` pinned to one CPU. These
are pooled medians over three starts after each warmup, with 36 rounds
for the waiter cases and 30 for revision. Each cell reports milliseconds
and timed allocations. Construction is outside the timed region.

| Case | Map only | Inline head | External |
| --- | ---: | ---: | ---: |
| 50,000 FIFO handoffs | 4.407 / 1 | 2.384 / 0 | event-listener 3.521 / 50,001 |
| 6,250 broadcasts of eight | 3.449 / 6,250 | 3.569 / 6,250 | event-listener 3.040 / 50,000 |
| 16,384 revision pairs | 1.589 / 16,384 | 1.305 / 0 | Tokio watch 3.057 / 0 |

The revision case avoids 6,029,312 bytes of allocation traffic. Each
shared event's mutex and state now occupy 112 bytes instead of 64 on
this x86-64 host. The eight-listener sample increased by 3.5% and
remains slower than event-listener. An earlier singleton extraction
trial retained the tree node but slowed revisions and was discarded.
These measurements cover immediate polls, excluding scheduler latency.

## Listener completion and callback failure

A ready poll marks its ticket with the reserved maximum key. Drop can
then skip the lock. Registration rejects that key before insertion.
[Verus](../crates/ritsu/proofs/listener.rs) checks the shared refresh
and retirement bodies, conditional withdrawal and a three-observer
client with linear pointer permissions. Each observer is reclaimed once
on replacement, cancellation, broadcast or an unused wake. The client
also checks that dropping after selection cannot withdraw a new arrival.
It models owned observer payloads and leaves the Rust Waker vtable and
callback execution trusted. Replacing the sentinel assignment with zero
fails the poll postcondition. The [Loom test](../crates/ritsu/loom/tests/wait_map.rs)
races replacement and cancellation with batch extraction.

Broadcast previously stopped at a panicking observer and left other
selected tasks asleep. It now visits the rest before resuming the first
panic on unwind builds, assuming ordinary panic payload destruction.
The public regression runs under Miri. The [follow-up sample](../perf/listener.csv)
with the same harness and inlining changes measured 3.275 ms for grouped
broadcasts versus 3.012 for event-listener. Single handoffs measured
4.313 versus 3.388 ms and Notify 4.060 versus 3.394 ms.

## Subscription rights across competing operations

The channel now executes [poll_retry](../crates/ritsu/src/primitives/subscription_steps.rs)
under the queue mutex and takes the ticket on cancellation. The
[subscription proof](../crates/ritsu/proofs/subscription.rs) tracks
live ticket keys, including selected retries absent from the map.
Dispatch adds exactly its chosen key to the retry set, decreasing the
target's rank on selection of a predecessor. Poll and cancellation remove
exactly the old ticket from the retry set. Replacing a queued observer
keeps its rank. Reporting a spurious pending poll as ready fails its
contract. In the shared body a selected waiter that loses a race takes a
fresh key behind existing peers. Channels no longer use that branch. See
[bounded overtaking](#bounded-overtaking).

These local steps require correct registration of live future keys and
eventual repoll or cancellation. Selected retries recheck and commit
under the same lock. This closes the earlier interval in which a caller
had released its retry right before committing. The ticket count alone
cannot establish global progress. The [Loom schedules](../crates/ritsu/loom/tests/retry.rs)
and [public tests](../crates/ritsu/tests/native_sync.rs) cover refill,
requeue and cancellation. Channel close and paired wakes drain the
remaining callbacks before propagating an unwind, and blocking consumers
are notified first.

## Progress with finite interference

The [temporal client](../crates/verus-async/temporal/permit.rs)
imports the executable queue, subscription and payload proofs in one
verification run. Extraction and competitor cancellation project to
both the permit and retry progress relations. It checks the selected
repoll, closure, payload commit and rejoin cuts against the retry
relation. Physical rank is bounded by BTreeMap length.

For a live noncancelling operation, assume repeated service or removal
of predecessors, eventual repoll after selection, and continued execution
of an attempt. If the operation loses finitely many races, it eventually
commits or observes closure. Every lost race spends one unit of a finite
ghost budget. Rejoining the queue can increase the number of predecessors.
The ranking function gives each remaining loss enough weight to cover
any new queue rank. A mutant rejoining without spending that unit fails
the proof. Run `bash scripts/temporal.sh` for the positive client, which
verified 55 items including imports.

The theorem cannot guarantee a finite number of losses against endless
barging. It checks the projections of individual steps, assuming a
history assembled according to the transition relation. It leaves
scheduler fairness, callback delivery, mutex progress and complete
trace assembly as obligations.

### Bounded overtaking

[FairQueue](../crates/ritsu/src/channel/fair.rs) now decides admission for
channel senders and receivers. A newer caller can take the unit a waiter was
woken for once. The waiter then becomes overdue, keeps its ticket and has one
unit set aside until it completes, is dropped or observes closure. A caller
without a ticket needs more available units than there are overdue waiters. A
selected waiter needs more than there are older overdue waiters. If a waiter
is refused while units remain, it passes its retry to a sleeping older waiter.

The [reservation and coverage proofs](fair-queue.md) check admission,
restoration, cancellation and selected payload movement. From its first
registration a bounded single-item operation eventually resolves given
supply and service of the oldest selected ticket, including a poll with
quota. Newer callers can continue to compete throughout. The earlier generic
retry proof still uses a finite-loss premise. `recv_batch_blocking` takes
the complete queue and can overtake asynchronous receivers repeatedly.

## Endpoint and backpressure comparison

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin channels`.
The [raw sample](../perf/channels.csv) uses each native endpoint type
with an independent LocalExecutor per OS thread on both implementations.
Each run delivers 16,384 messages. SPSC uses 1 sender and 1 receiver,
MPSC uses 4 and 1, and MPMC uses 4 and 4. Each receiver has a fixed
quota. The harness checks all identities exactly once and validates
per-sender order within each consumer's observations. Latency begins
before the send attempt and includes queueing and backpressure. Elapsed
time runs from the start barrier through the last receive. Results use
the median across eight alternating rounds after warm-up.

| Endpoint | Capacity | Elapsed ms, Ritsu / async-channel | p50 µs | p99 µs | p99.9 µs |
| --- | ---: | ---: | ---: | ---: | ---: |
| SPSC | 1 | 313.53 / 201.25 | 23.21 / 18.54 | 108.69 / 66.47 | 567.65 / 232.14 |
| MPSC | 1 | 345.59 / 217.59 | 72.06 / 38.09 | 597.01 / 319.76 | 2183.66 / 1254.88 |
| MPMC | 1 | 337.48 / 141.45 | 72.40 / 16.43 | 630.42 / 212.08 | 2511.34 / 413.75 |
| SPSC | 64 | 2.66 / 3.38 | 4.66 / 2.88 | 25.86 / 35.36 | 89.61 / 77.78 |
| MPSC | 64 | 15.03 / 18.36 | 19.31 / 4.43 | 273.98 / 858.59 | 470.89 / 1204.23 |
| MPMC | 64 | 6.49 / 9.71 | 8.90 / 4.01 | 38.98 / 131.17 | 94.01 / 247.98 |

All capacity-one cases favor async-channel on this shared host. Capacity
64 reduces elapsed time for Ritsu with higher median message latency.
The samples do not isolate executor parking from queue contention.

## Capacity-one retry cost

After a failed transfer on a one-slot channel, a new subscription
samples a relaxed occupancy hint up to 128 times before taking the
registration lock. The probe returns no readiness decision. A stale
sample only changes the delay. Pending tickets never probe. A shared
miss counter reduces the limit to one after 32 misses. A hit or counter
rollover restores the short spin window. Updates can overwrite each
other because the counter is only a tuning hint. This spends CPU to
avoid park and wake cycles when a remote peer is active.

[Verus](../crates/ritsu/proofs/channel_hint.rs) checks the shared
bounded countdown and exact subscription outcome with arbitrary stale
samples. A backed-off poll reads exactly once. Otherwise early exit
requires a final sample that suggests progress. A nondecreasing countdown fails the
postcondition. [Loom](../crates/ritsu/loom/tests/channel_hint.rs) runs
the atomic probe and a publication race in the one-sample mode. The
latter checks the receiver and sender on both stale observations.
It also runs the full countdown without competition. Neither load
nor store supplies ordering for payloads. The mutex remains mandatory.

Occupancy is derived from the post-commit queue length. Capacity one
publishes a Boolean and other capacities issue no advisory store.
The [iRC11 client](../crates/verus-memory/irc11/channel_hint.rs)
matches the Relaxed operations and examines a single update from an
initial sample. It identifies the value and message for both possible
timestamps. An independent causal edge to the publisher rules out the
earlier sample. A mutation requiring this freshness without such an
edge must fail. Longer histories are covered only by the arbitrary-sample
probe argument. Source checks cover enqueue, dequeue, batch drain and
the locked recheck after probing.

The [repeat](../perf/channels-hint.csv) used the same channel harness.

| Capacity-one endpoint | Original ms | Repeat ms | async-channel repeat ms | Repeat p99 µs, Ritsu / async-channel |
| --- | ---: | ---: | ---: | ---: |
| SPSC | 313.53 | 3.91 | 260.16 | 0.89 / 50.21 |
| MPSC | 345.59 | 77.17 | 195.92 | 108.01 / 313.59 |
| MPMC | 337.48 | 40.64 | 125.25 | 59.28 / 198.78 |

The [one-thread control](../perf/src/bin/turns.rs) runs 32,768 transfers
in two futures sharing one driver. Use the same command with `--bin turns`.
Twelve alternating samples after warm-up measured median one-slot time
of 7.749 ms [before](../perf/turns-before.csv) and 7.247 ms
[after](../perf/turns.csv), versus 5.464 for async-channel in the
repeat. Capacity 64 measured 0.761 and 0.664 ms respectively. Dedicated
thread samples vary sharply with scheduling. These shared-host timings
do not establish a speedup on other machines, CPU efficiency or a bound
on end-to-end delay. Measure CPU and pinned-core distributions before
extending the optimization to other capacities.

## Reset events

`primitives::ManualResetEvent` registers at the call to `wait`.
Setting detaches all registrations under one lock, then invokes the
callbacks after unlock. Calls while open return an already selected
future. Reset affects later registrations only. A set-reset pair is
therefore observable by an unpolled wait created before the pair.

`primitives::AutoResetEvent` uses Notify's existing one-credit pool.
It queues on first poll. Setting selects one queued waiter or stores a
single credit. An idle signal may be consumed synchronously with
`try_wait`. It cannot steal a reservation. Dropping a selected wait
forwards or coalesces its credit.

[Verus](../crates/ritsu/proofs/reset.rs) checks manual registration,
batch extraction, reset, later-arrival isolation, shared free-credit
consumption and auto-reset coalescing (24 including imports). Inverting
the merge condition fails the postcondition. [Loom](../crates/ritsu/loom/tests/reset.rs)
races set-reset with registration and signal consumption with coalescing.
[Public tests](../crates/ritsu/tests/reset.rs) also run under Miri,
including a callback that resets and registers inside wake. Neither
callback progress nor full future refinement follows from these cuts.
The comparisons below cover pulses and coalescing.

## Affinity and CPU control

[Process samples](../perf/channel-cpu.csv) compare two release builds
of the same channels harness differing only in the channel hint change.
Build `--bin channels` with the pre-hint and current channel module
respectively, then run
`python3 perf/channel_cpu.py /path/to/before /path/to/hint`.
The [driver](../perf/channel_cpu.py) alternates build order, runs each
case as an isolated process under Linux taskset, and discards the first
round when computing these medians over eight pairs. All cases transfer
16,384 messages through a one-slot channel. CPU sums user and system
time for the process, including startup and validation. Elapsed time
covers the transfer only.

| Logical CPUs allowed | Case | Elapsed ms, before / hint | CPU ms, before / hint | p99 µs, before / hint |
| ---: | --- | ---: | ---: | ---: |
| 1 | SPSC | 34.29 / 33.59 | 36.12 / 35.60 | 9.88 / 11.84 |
| 1 | MPSC | 42.21 / 43.10 | 45.06 / 44.82 | 43.34 / 48.84 |
| 1 | MPMC | 52.51 / 52.47 | 54.32 / 54.83 | 46.11 / 45.14 |
| 9 | SPSC | 242.09 / 3.73 | 194.06 / 8.91 | 77.04 / 1.27 |
| 9 | MPSC | 288.10 / 78.28 | 222.24 / 145.68 | 245.93 / 162.57 |
| 9 | MPMC | 280.56 / 16.73 | 223.65 / 56.32 | 239.68 / 62.57 |

The single-CPU elapsed medians changed by at most 2.2%. SPSC and MPSC
single-CPU p99 rose by 1.96 and 5.50 µs. With all nine permitted CPUs
the hint reduced measured CPU and elapsed time in all three topologies.
This compares allowed CPU sets on a shared VM. It neither pins each
thread individually nor controls host scheduling or physical placement.

## One-shot observer progress

The [executable registration proof](../crates/verus-async/proofs/registration.rs)
checks the one-shot observer swaps independently of the temporal library.
After resolution a publisher may take the original observer before or
after a replacement. The proof accounts separately for replacement,
callback and terminal cleanup using two arbitrary owned values.
This is a split handshake, including intermediate states hidden inside the
fused channel lock. It assumes a claim results in callback service.

The [registration temporal client](../crates/verus-async/temporal/registration.rs)
imports the single-poller handshake and checks executable observer
replacement, claim, slot publication, abandonment, take and unregister
against its relation. Once resolved, a waiting receiver can pass through
claim, callback delivery, repoll and cleanup. Each required service cut
decreases the remaining count, bounded by four. Other steps cannot
increase it. This proves conditional eventual completion with weak
fairness for the outstanding stage. Done includes cancellation. For a
live receiver, successful resolution is the payload or the closed error.
The theorem assumes initial polling, eventual publisher service, callback
delivery and repoll when required. It leaves raw waker identity, actual
scheduler fairness and complete trace assembly open.

The client verified 26 items including imports. A mutation stuttering
instead of claiming a pending callback fails the strict decrease.
[Loom](../crates/ritsu/loom/tests/registration.rs) checks the shared
slot and observer bodies under one mutex and a replacement concurrent
with publication or abandonment. A [public regression](../crates/ritsu/tests/channel.rs)
holds the old callback open while a new poll completes and the receiver
drops. The tests also passed under Miri.

## Writer admission and reader retirement

The writer holding the FIFO turnstile is the sole possible drain
listener. A pending writer stores one observer in the data mutex.
Replacement, cancellation and the last reader each return an observer
to the caller for disposal or wake after unlocking. The cancellation
guard owns the turnstile permit until after unregistering. Thus a
successor cannot lose its registration to an older writer's destructor.

Readers acquire an Arc and a recorded reference under the same mutex.
Drop releases the Arc before reporting departure. Recorded references
can include a reader between these steps, so the count is conservative.
After the writer acquires the gate it cannot race a new reader admission.
Only the final report takes a writer observer. This removes the separate
broadcast queue and the sampled strong-count test.

[Verus](../crates/ritsu/proofs/drain.rs) checks the production count,
observer and reservation bodies, including a linear allocation witness
with arbitrary overlap of physical and recorded releases, and a
cancellation handoff (14 items). Inverting the last-reader test fails
the contract. This models physical release with an SC atomic permission
and assumes the Rust Arc contract. [Loom](../crates/ritsu/loom/tests/drain.rs)
interleaves two departing readers, a writer and a separate cancellation
race. The [actual guard tests](../crates/ritsu/tests/drain.rs) also passed
under Miri. Eventual service still assumes existing readers drop, their
reports complete and a woken writer is polled.

In the release `sync` harness 100,000 immediate write/read pairs measured
7.347 ms [before](../perf/drain-before.csv) and 5.483 ms
[after](../perf/drain.csv) versus 6.072 ms for async-lock in the retest.
Each median includes seven rounds per engine after excluding warm-up
round zero. Contended tail latency needs a separate comparison.

## Mutex reservation refinement

The [Mutex client](../crates/ritsu/proofs/mutex.rs) relates the map
domain to live acquisition rights. With no reservation these sets agree.
With a reservation exactly one live key is absent and the payload must
be stored. Only the absent live key can consume or forward that value.
It checks initial state, uncontended attempts, polling, withdrawal and
guard return, including the empty queue shortcut. A linear allocation
witness follows guard return, selected cancellation, attempted bypass
and successor acquisition. Removing the fast path's reservation check
fails its postcondition. The client verified 33 items with imports.

The runtime and [Loom](../crates/ritsu/loom/tests/mutex.rs) execute
the same map transitions. The race combines cancellation, release and
a newcomer attempting acquisition before the survivor polls. Callbacks
and observers returned from these transitions run after unlock. The
runtime builds the guard before disposing of an unused observer so a
destructor unwind still returns the value. This local refinement assumes unique live keys and guard payloads.
The independent client proof below establishes both properties. New
queue insertions require ticket space and cuts require serialization.
It does not verify Rust destructor scheduling or external callbacks.

Median times across seven post-warmup `sync` rounds for 100,000 immediate acquisitions
were 1.047 ms [before](../perf/drain.csv), 1.015 ms
[after](../perf/mutex.csv) and 1.099 ms for async-lock in the retest.

## Mutex value storage

The mutex used to move the protected value into the guard on every lock and
back on every unlock. The cost grew with the value. Guards, and every future
that held one across an await, contained the whole value. Three designs were
built and compared.

| Design | Lock path | Other effects |
| --- | --- | --- |
| Move the value | Copies the value several times per critical section | No allocation. A forgotten guard loses the value |
| UnsafeCell and a unit key in the slot | Constant | No allocation. One unsafe Sync impl and two unsafe dereferences. The value survives a forgotten guard |
| Box in the slot | Constant | One allocation per mutex, none for a zero-sized value. Safe code. A forgotten guard leaks the value |

The runtime uses the box. The table shows median ns per operation with
quartiles from the [benchmark](../perf/src/bin/lock_payload.rs) and its
[summary](../perf/lock-payload.csv). `free` locks without contention,
`handoff` passes the lock to a queued waiter, `scattered` visits many locks
and `build` constructs and drops one.

| Case | Bytes | Moved | UnsafeCell | Boxed | tokio | async-lock |
| --- | --- | --- | --- | --- | --- | --- |
| free | 8 | 21 (20–53) | 21 (20–49) | 21 (20–47) | 25 (24–26) | 16 (15–40) |
| free | 1024 | 79 (78–83) | 21 (20–49) | 21 (20–44) | 25 (24–26) | 16 (16–17) |
| free | 65536 | 8303 (6385–14587) | 38 (35–73) | 42 (36–74) | 59 (45–99) | 43 (35–72) |
| handoff | 8 | 55 (53–147) | 52 (51–137) | 54 (53–145) | 51 (50–55) | 117 (114–248) |
| handoff | 1024 | 208 (205–220) | 52 (51–138) | 54 (53–61) | 51 (50–52) | 117 (115–123) |
| handoff | 65536 | 12405 (11847–19288) | 78 (72–185) | 88 (79–195) | 59 (57–136) | 135 (130–292) |
| scattered | 8 | 42 (40–143) | 42 (40–151) | 52 (46–82) | 49 (45–152) | 116 (78–223) |
| scattered | 1024 | 213 (202–459) | 77 (66–140) | 74 (67–188) | 80 (72–179) | 94 (88–208) |
| build | 8 | 5 (5–14) | 5 (5–14) | 16 (16–40) | 3 (3–3) | 0 (0–1) |
| build | 1024 | 20 (20–20) | 19 (19–46) | 51 (50–92) | 32 (32–33) | 15 (15–16) |
| build | 65536 | 1162 (1128–1203) | 1172 (1089–2354) | 1444 (1356–3040) | 3132 (2977–5703) | 1170 (960–2264) |

- Moving cost four times as much at 1 KiB and over a hundred times as much at
  64 KiB. Its guard for 64 KiB took 65,552 bytes. All guards now take 16.
- For 8 bytes the box did not differ from moving the value. The
  [earlier prototype](in-place.md#local-timing) found it faster. The results disagree, and
  nobody has resolved it. See the [decision](decisions/0035-mutex-storage.md).
- The cell and the box did not differ measurably on the lock paths up to
  1 KiB. The medians at 64 KiB differ by less than the quartiles.
- The cell saves the allocation, about 11 ns for a small value and 32 ns at
  1 KiB per mutex, and about 10 ns per visit to a scattered small lock.
  Locks are usually built once and often sit in an Arc that is allocated
  anyway. This does not justify unsafe code. Reconsider it if a workload
  creates mutexes on a hot path.
- With four threads racing for one lock, the quartiles span up to two orders
  of magnitude. Only the drop at 64 KiB, from 19.4 µs to 0.3 µs, is clear.

The samples come from six runs of each build in alternating order, with 20
rounds each after a warmup, on an Apple Silicon machine with a load average
near 300. Engines rotate within each round. The tokio and async-lock columns
come from the runs of the boxed build. Run
`cargo run --release --locked --manifest-path perf/Cargo.toml --bin lock_payload`.

The slot bodies are generic over the payload, so the proofs of tickets,
handoff and guard return hold for a box without changes. The
[lock handle proof](../crates/ritsu/proofs/lock_handles.rs) already stores a
pointer with a linear permission. Its `boxed_payload` client runs the slot
bodies with `Box<T>` and writes through the box. The `boxed_owner_handoff`
client checks the move out of each borrowed shell, a release with a queued
successor, rejection of a competing take and an update through the successor's
box. [Source checks](../scripts/sync-control.sh) guard both owned constructors,
the disarm and the two guard destructors. Stable allocation addresses,
`Arc` lifetimes, forgetting the empty shell and invocation of `Drop` remain
Rust assumptions. The cell would keep the ticket and payload proofs
too, with a key as the payload, but relating the key to the cell would add a
trusted boundary.

RwLock keeps its representation. It stores an Arc, so readers clone and writers
move only a pointer, and a write never copies the value.

`Mutex::lock_owned` and `try_lock_owned` return a guard that holds an Arc of
the mutex. They use the same queue and return path. A guard mapped to a field
would need unsafe code or a stored projection, so there is none.

`RwLock::read_owned`, `write_owned` and their `try_` forms do the same. They
await the borrowing form and move the access out of its guard, so admission,
the writer turnstile, cancellation and budget charges are the same code. A
write guard moves the gate permit together with the value and still returns
the value first. The source checks cover the constructors, both disarms and all
four destructors. The proofs of the turnstile and of the reader ledger concern
those shared bodies and did not change. The stress model mixes owned and
borrowing calls in one queue.

## Credit conservation from live keys

Semaphore and Notify now serialize cancellation and forwarding under
one mutex. Polling a selected credit consumes the acquisition ticket.
On a ready path a temporary delivery guard covers the interval between
taking the pool handle and discarding the unused observer. If that
destructor unwinds, the guard returns the credit.

The [credit client](../crates/ritsu/proofs/credit.rs) models outstanding
future rights as a set of live keys. The physical queue is a subset.
Each live key absent from the queue owns a credit. The initial state,
fast acquire, slow registration, replacement, grant, poll, cancellation
and release preserve the equality of capacity and the sum of free,
selected and held credits. It checks FIFO selection and the upper bound
on the free count before incrementing, including at maximum capacity.
Coalescing uses a separate one-buffered-signal invariant for Notify.
Removing redelivery on selected cancellation fails the postcondition.

The client verified 35 items including imports. The argument assumes
unique ticket ownership, accurate held-credit accounting and serialized
operations. It does not verify Rust unwind or callback internals.
[Loom](../crates/ritsu/loom/tests/credit.rs) races two simultaneous
releases against cancellation and exercises signal merging. Miri covers
the actual grant, cancellation and auto-reset behavior. Immediate
acquire and drop measured a median 1.355 ms [before](../perf/mutex.csv)
and 1.326 ms [after](../perf/credit.csv), versus 1.970 ms for async-lock,
across seven post-warmup rounds of 100,000 operations.

## Barrier, countdown and worker groups

The reusable barrier now counts its pending tickets directly under a
single mutex. A fresh last arrival detaches the round and becomes its
only leader. A repoll keeps a live registration or observes selection
from an earlier round. A dropped participant removes only its own ticket.
Zero participants retain the previous single-participant behavior.

`sync::CountdownLatch` accepts a fixed initial count and opens exactly
once. Further decrements do nothing. `sync::WaitGroup::worker` returns
a move-only completion guard. Dropping the guard or calling `done`
reports that worker's departure. Register work before starting it.
Both waits register at first poll. On transition to zero the whole batch
is selected before releasing the count mutex. Refilling a WaitGroup
cannot revoke completion of an older waiter. Dropping a wait unregisters
only that observer. Forgetting a worker prevents the group from draining.

The [group client](../crates/ritsu/proofs/groups.rs) verifies leadership,
capacity, generation isolation, counter bounds and zero transitions
with the production queue operations (31 items). Allowing registered
repolls to become leaders fails its contract. [Loom](../crates/ritsu/loom/tests/groups.rs)
races last arrival with cancellation and work completion with refill.
The [public tests](../crates/ritsu/tests/groups.rs) include task abortion
and also run under Miri. Progress assumes enough noncancelled participants,
eventual guard destruction, callback delivery and polling. Dynamic groups
use the existing ticket space and do not require a wrapping generation.

## Group and signal costs

Run `cargo +stable run --release --manifest-path perf/Cargo.toml --locked --bin groups`.
The [harness](../perf/src/bin/groups.rs) uses direct polling on the
same thread and checks wake counts, both barrier roles and the final
revision. The [pre-inline samples](../perf/groups.csv) cover ten alternating
rounds after warm-up, with 16,384 iterations per case. Time includes
allocation counters. Counts are allocator calls per round.

| Case | Ritsu median ms / allocations | Tokio median ms / allocations | async-lock median ms / allocations |
| --- | ---: | ---: | ---: |
| Barrier with two participants | 1.060 / 16,384 | 0.920 / 0 | 1.807 / 16,386 |
| Pulse to two registered waits | 2.355 / 16,384 | 1.067 / 0 | — |
| Coalesce two signals before one wait | 0.290 / 0 | 0.387 / 0 | — |
| Publish two revisions to one listener | 1.535 / 16,384 | 3.048 / 0 | — |
| New latch with four decrements | 1.377 / 32,768 | — | — |
| New group with four worker drops | 1.926 / 32,768 | — | — |

The pulse compares manual set followed immediately by reset with Tokio
notify_waiters. The outstanding waits receive the same edge. Between
pulses their APIs have different persistence. The revision comparison
uses Tokio watch with a u64 payload, while Ritsu advances an internal
revision. Neither measures payload-copy workloads. The manual pulse
remains substantially slower and allocates a map node per round. Small
registration storage and removal of redundant lock acquisitions need
profiling before changing the verified registration path. The latch and
worker costs have no matched external baseline here. Only the isolated
performance workspace enables Tokio synchronization.

## Once initialization and condition variables

`sync::OnceCell` and its `sync::OnceLock` alias offer shared asynchronous
initialization. Construction is constant and notification state is lazy.
One FIFO Mutex guard serializes initializers. Callers recheck after acquiring
it. Failure, unwinding or cancellation releases the turn without publishing.
`wait` observes publication without participating in initialization.
Recursive initialization of the same cell can deadlock. Exclusive
`take` also resets the notification state. The standard library OnceLock
stores the published value and the lazily created coordination state.
Only the waiting and initialization protocol is native. Shared ticket
installation and detachment bodies prove the observer selected before
publication is exactly the one returned to the publisher. A late waiter
uses the published value after rechecking. The projection assumes the
OnceLock read and the identity of a cloned cancellation token.

### Unwinding during initialization and reacquisition

An abandoned input, initializer or predicate can have its own failing
destructor. Its private guard is created before the first suspension,
including when the call is never polled. The ordinary drop path
propagates its first failure. During an existing unwind, destruction
is isolated so it cannot replace the active failure. The initializer
future stays pinned. Once it returns, the result stays guarded until
the future has been cleared in place. A failed cleanup leaves the cell
empty. The [regressions](../crates/ritsu/tests/initialization.rs) use
isolated subprocesses for aborts. The [Miri run](https://github.com/mkusaka/ritsu/actions/runs/52098201313/job/161092732241)
checks cancellation and the completed future case directly.

[Verus](../crates/ritsu/proofs/channel_disposal.rs) checks transfer
of the private value through the publication recheck, the elected
factory call and the returning path through retirement. The
[dispatch checks](../scripts/future-cuts.py) cover the concrete poll,
drop and condition notification sequences. The implementation still
relies on Rust pin projection, unwinding drop glue, the panic catcher
and the behavior of user callbacks. In particular, independently
panicking fields inside a single user destructor are outside the
catch boundary. A forgotten future performs no cleanup.

`sync::Condvar` registers a ticket before releasing its Mutex guard.
A selected wait retains its cancellation right until it has reacquired
the same mutex. Dropping during reacquisition forwards a selected single
notification. Broadcast records the next unused ticket and detaches the
batch. Cancellation of a ticket that a broadcast detached cannot wake a
post-broadcast arrival. A ticket selected by notify_one was not detached,
so a later broadcast does not end its right to forward. Those tickets are
recorded until they reacquire the mutex. Notifications do not buffer. Check the predicate with
`wait_while` because a competing caller may change it before reacquisition.

The [initialization client](../crates/ritsu/proofs/initialization.rs)
checks gate recheck after success or abandonment using the executable
mutex cuts, as well as condition cancellation and generation
isolation. The same ordered map operations track single selections in
production, Loom and Verus. The proof checks that these keys are disjoint
from registrations, a selected single passes to the oldest current waiter
on cancellation, and a detached broadcast never forwards. This assumes the
future retains its ticket until reacquisition or cancellation. Ignoring the
broadcast boundary or dropping a single selection fails the contracts. [Loom](../crates/ritsu/loom/tests/initialization.rs)
checks a locked publication model and the actual map operations.
[Public tests](../crates/ritsu/tests/initialization.rs) also run under
Miri. They cover panic, cancellation, contention across drivers, predicate
loops and notification forwarding. The proof assumes standard library
storage, serialization and fair delivery. No bounded time guarantee or
independent performance result follows from the checks.

## Combined channel retry and payload mutation

A blocked send now owns its value in a one-use operation. At the first
eligible repoll, the [shared retry decision](../crates/ritsu/src/retry_cut.rs)
commits it under the same mutex as the readiness check and registration
update. A failed eligibility check leaves the operation intact. Receive
follows the same rule. There is no second race for the slot between
a successful recheck and the payload operation. A competing caller can
still take the slot before the recheck.

[Verus](../crates/ritsu/proofs/composed.rs) checks the concrete map,
payload and closure transitions and the shared conditional operation
(47 items including imports). A mutation running the operation only on
an ineligible poll fails. Selected retries now project directly to
requeue or completion in the temporal theorem. The client assumes the
channel mutex covers the transaction, dispatches the correct side and
serializes closure with detaching both registration maps. It leaves
actual wake delivery and scheduling as progress assumptions.
[Loom](../crates/ritsu/loom/tests/retry.rs) checks selected send against
close and a competing publisher, and selected receive against a competing
consumer. The ring worker batch API is unchanged.

[CPU control](../perf/retry-cpu.csv) used
`python3 perf/channel_cpu.py BEFORE AFTER composed` with the same hints
enabled for both builds. On the nine-CPU set, median wall time for 16,384
single-slot transfers changed from 6.12 to 5.32 ms for SPSC, 82.53 to
82.40 ms for MPSC and 41.69 to 25.25 ms for MPMC. CPU time changed
from 12.32 to 13.31, 147.62 to 161.06 and 91.80 to 82.43 ms respectively.
On one pinned CPU, elapsed time changed from 33.97 to 32.63, 41.27 to
42.38 and 52.69 to 52.48 ms. Shared-host scheduling remains a source
of variability. The MPSC CPU increase needs a larger controlled sample.

## Broadcast and watch

`channel::broadcast::channel(capacity)` maintains a bounded, ordered
history of Arc snapshots. A slow receiver gets `Lagged(n)` for the
exact skipped prefix and resumes at the oldest retained item. The last
read transfers the history's Arc directly to the caller. A dropped
receiver releases any prefix that no surviving receiver needs. Payload
destructors run after unlocking. Snapshots held by callers remain live.

A counter at each boundary counts receivers whose next read starts there.
Lagging cursors share the first counter but keep their exact revision.
Appending a value creates a new trailing counter. Eviction merges the
oldest two counters, preserving the number of delayed readers. A clone
increments its source counter. A new subscriber starts at the end. Reads,
clones and subscriptions update a constant number of counters. Leaving
can release several entries, with work proportional to the released prefix.
Publication still uses a growable deque and may wake multiple listeners.

`channel::watch::channel(initial)` retains only the latest immutable
snapshot. `latest` does not advance the change cursor and `changed`
coalesces intermediate publications. A newly subscribed receiver starts
caught up. Cloning a receiver copies its cursor in either protocol.
Neither requires Clone on the payload.

Send commits synchronously under one mutex and returns the number of
receivers at commit. A closed channel or one with no current receivers
returns the original value. A publisher can create new receivers after
temporary disconnection. On a watch channel, `send_replace` and
`send_modify` also store a value without receivers. send_modify edits a
clone outside the lock and publishes it only if the revision is unchanged,
otherwise it repeats on the newer value. Explicit close, the last publisher dropping or
the last representable revision seals publication. Receivers drain
available data before closure. Dropping a pending receive leaves the
cursor intact. Public APIs are also reexported from `sync`.

The [proof](../crates/ritsu/proofs/fanout.rs) checks the shared cursor,
publication, counter and release bodies. A ghost sequence of live cursors
justifies the count at each boundary across admission, cancellation,
eviction and reading. A zero first count implies every cursor has passed
the retired value. A linear pointer witness releases ownership exactly
once after two readers finish or one withdraws. The proof assumes that
the runtime indexes the correct counters and serializes operations, plus
standard Arc ownership and event delivery. It does not verify Rust's
destructor loop. The [negative control](../scripts/sync-control.sh) rejects
early retirement with one reader outstanding. [Loom](../crates/ritsu/loom/tests/fanout.rs)
races a read, withdrawal and eviction as well as publication and close.
[Tests](../crates/ritsu/tests/fanout.rs) check weak-reference retention
after 4,096 mixed operations at each of three capacities, exact lag and
destructor reentry. Miri runs a shorter mixed trace.

### Releasing broadcast values after the last read

The [paired samples](../perf/broadcast-retention.csv) compare the same
release `fanout` harness before and after the counter change. Four paired
runs on Linux CPU 7 alternated build order. Each cell is the median time
in nanoseconds across 48 rounds of 16,384 transactions, excluding round
zero. The Tokio column uses the after-build samples.

| Transaction | Before | After | Tokio |
| --- | ---: | ---: | ---: |
| Broadcast to two receivers | 36.48 | 30.42 | 44.84 |
| Cold broadcast, capacity one | 99.64 | 101.97 | 89.57 |
| Watch update | 77.01 | 75.68 | 144.19 |
| Cold watch | 110.67 | 112.71 | 227.23 |

Cold broadcast requested 184 bytes in four allocations, down from 192
by reserving one entry on the first send at capacity one. Cold watch
rose from 192 to 208 bytes in five allocations due to shared metadata.
Larger broadcast histories use an additional machine word per slot.
These are instrumented same-thread samples on a shared host. They do not
measure contended delivery or establish significance for small changes.

## Initialization and fan-out comparisons

The [release harness](../perf/src/bin/fanout.rs) samples 16,384
same-thread transactions with directly polled futures. Reproduce with
`cargo run --release --locked --manifest-path perf/Cargo.toml --bin fanout`.
Round zero warms up and the next twelve alternate engine order. These
are medians in milliseconds with allocation counts for each whole batch.
The [initial run](../perf/fanout-before.csv) used an owned semaphore
permit and immediate observer allocation. The [second run](../perf/fanout.csv)
uses a borrowed FIFO Mutex guard, a fast publication check and a lazy
token. A second check under the token lock prevents a late observer
from sleeping after publication. Loom checks this race.

| Case | Ritsu before | Ritsu after | Tokio in second run | Allocations after, Ritsu / Tokio |
| --- | ---: | ---: | ---: | ---: |
| New cell, successful initializer | 1.487 | 0.761 | 0.517 | 0 / 0 |
| Already initialized cell | 0.133 | 0.013 | 0.022 | 0 / 0 |
| Watch, one pending observer | 1.467 | 1.448 | 2.256 | 32,768 / 16,384 |
| Broadcast, two active receivers | 0.739 | 0.735 | 0.732 | 16,385 / 16,384 |
| Condition wait, signal and reacquire | 2.031 | 2.046 | — | 1 / — |

Observers consume an immutable Arc snapshot on both engines. The watch
case includes one suspended receive and one publish. Both broadcast
receivers drain immediately and check pointer identity. Tokio has no
corresponding condition primitive here. These results include allocator
instrumentation and exclude driver scheduling, contention and tail
latency. The ready path is especially sensitive to compiler inlining.
Remaining costs include cold cell initialization and one additional
watch registration allocation per wait.

## Zero-capacity FIFO rendezvous

`channel::rendezvous::channel()` creates cloneable endpoints. Existing
positive-capacity constructors keep their validation. A send completes
successfully only after a receive has returned its value. Offers are taken
in the order of their senders. A new offer wakes the oldest receiver, which
takes a value in the poll that completes it. Until then the value belongs
to the sender. Receivers follow [bounded overtaking](#bounded-overtaking).

Cancelling a receiver therefore never loses a value. If it had already been
woken, the next receiver is woken instead. Cancelling a sender withdraws an
offer that was not taken. There is no nonblocking send, because it would
have to report success before knowing whether the value is taken. Closing
either side detaches observers and wakes them outside the lock. Each
unmatched sender recovers its own failed offer. No locks cross suspension
or user callbacks.

The [proof](../crates/ritsu/proofs/rendezvous.rs) checks that accepting an
offer selects the oldest sender and preserves both ownership maps under
their domain invariants. A linear pointer client recovers an offer exactly
once on acceptance or closure. It does not cover the receiver queue.
[Loom](../crates/ritsu/loom/tests/rendezvous.rs) races acceptance with
withdrawal, close and another receiver.
[Public tests](../crates/ritsu/tests/rendezvous.rs)
run under Miri and include cross-driver MPMC transfer, reentrant
destructors and deferred observation after close. The domain invariants
across all polls, last-endpoint Arc drops and scheduling fairness are
still assumptions. No cross-engine benchmark has been established.

## Byte pipe

`channel::pipe::pipe(capacity)` creates a single reader and a single
writer sharing a preallocated, initialized byte ring. Both implement the
native I/O traits including owned buffer operations. A successful partial
operation copies one contiguous prefix. A pending call transfers no bytes
and can be cancelled. Use `io::Transfer` to resume a sequence of completed
prefixes. Writer drop signals EOF after the buffered suffix drains.
Reader drop wakes blocked writers with BrokenPipe. User wakers run after
unlocking and registration is exclusive on each side.

The [proof](../crates/ritsu/proofs/pipe.rs) checks the executable cursor
updates, exact capacity, closure, positive progress and circular indexing.
With no quota, a ready operation yields without advancing either cursor.
A blocked operation still registers its observer, avoiding a self-wake
loop. The negative controls distinguish these two pending outcomes.
A logical slice replacement preserves all old unread bytes and appends
the new prefix in order. Draining preserves the unread suffix across a
wrap. Advancing a wrapped head to one fails verification (seven items
before mutation). Slice copying, locking and waker delivery remain trusted.
[Loom](../crates/ritsu/loom/tests/pipe.rs) checks first registration racing
the last endpoint drop with and without quota. [Miri tests](../crates/ritsu/tests/pipe.rs)
exercise cross-driver order, owned buffers, cancellation and resume.
Scheduling liveness and performance comparisons remain open.

## Dynamic phase membership

`sync::Phaser` registers a unique `Party` in the current phase.
`arrive_and_wait` completes when every remaining party has arrived.
Dropping a party withdraws its membership and any current arrival.
The last departure from a nonempty group also advances the phase.
The group accepts new parties again unless the counter reached its
terminal value. A cancelled arrival stays recorded on the party.
Retrying that call consumes the same transition even if the phase
already advanced. Dropping the party instead prevents a stranded seat.

The [proof](../crates/ritsu/proofs/phaser.rs) checks enrollment,
the executable transition and a refinement to sets of active and
arrived identities. Omitting the arrival decrement during deregistration
fails verification (three items before mutation).
[Loom](../crates/ritsu/loom/tests/phaser.rs) checks departure against
arrival and tests exhaustion. [Miri tests](../crates/ritsu/tests/phaser.rs)
cover cancellation, changing membership and multi-driver rounds.
Unique live identities, the event wake path and progress by all current
parties remain assumptions. No comparison result is claimed.

## Writer progress after admission

The [temporal drain proof](../crates/verus-async/temporal/drain.rs)
distinguishes the set of readers with a physical handle from those that
still owe a departure report. The former must be a subset of the latter.
The reported and physical counts each include one base reference.
Releasing a reader's handle or reporting its departure reduces the sum
of remaining obligations by one. Only the last report can select the
writer. The executable recheck and reservation then transfer the slot.

The existing temporal service theorem applies to this projection with
weak fairness for reader retirement and writer repoll. Both a writer
that encounters no outstanding reader and a writer that must drain
readers are covered. Ignoring physical releases in the rank fails the
atomic projection contract (20 verified items before mutation).
This starts when the non-cancelling writer owns the gate. The Rust Arc
contract, the gate's exclusion of later readers and fairness of the
projected execution remain assumptions.

## Priority messaging

`channel::priority::bounded` creates cloneable endpoints for a bounded
channel with 256 priority levels. Larger bytes come first. Ties use
commit order. Arrival serials reset only when the queue drains, with
closure on exhaustion. A pending operation retries after registering
for a capacity or data transition. An abandoned pending sender has
neither consumed a slot nor displaced an accepted message. The final
receiver discards any remaining values after releasing the lock.

The [proof](../crates/ritsu/proofs/priority.rs) checks the runtime key,
insertion and minimum-key extraction. It establishes preservation of
the serial bound and highest-priority delivery. Reversing priority
order fails the key contract.
[Loom](../crates/ritsu/loom/tests/priority.rs) exercises competing
inserts and exhaustion. [Miri tests](../crates/ritsu/tests/priority.rs)
cover cancellation, closure and reentrant disposal. An accepted
message can be overtaken only by a strictly higher priority at a fresh
serial. The [service proof](../crates/verus-async/temporal/priority_service.rs)
uses the production reset on extraction. It tracks the final serial
through one last overtake and both receives. Delivery requires continued
receiver service and no purge. Pending senders can still starve before
admission. The wake protocol and Rust locking remain separate.
Contention costs of broadcasting to competing waiters remain unmeasured.

## Actor mailbox

`channel::actor::bounded` combines a bounded MPSC and native one-shot
reply slots. Address clones can send a notification, request a future
response or await a reply. The actor owns the only mailbox and can move
a reply sender to a separate task. Graceful closure drains accepted work.
Dropping the mailbox abandons queued requests. Failed admission returns
the message, whereas a dropped reply after admission reports abandonment.
Cancelling the caller after admission does not retract the message.

Each send method returns a borrowing future. Constructing it immediately
puts the message under a cancellation guard. A request allocates its
reply only on first poll. The checked input transfer moves the message
into the FIFO send before the first suspension. The source check pins
this ordering for tell, request and ask. The admission function is shared
unchanged by the runtime, Verus and Loom.

[Reply cancellation inside the wake](../crates/verus-async/temporal/actor_reply.rs)
also carries the actual tracked reply endpoint through a capacity-one
FIFO. The actor drains the admitted request after sealing. Its reply
detaches the registered callback, which drops the receiver before
returning. A failed payload destructor can therefore outlive the
receiver endpoint. The proof retains the callback receipt through
disposal and checks the failure bit when that receipt retires. It
assumes the callback propagates the nested failure unchanged. A
regression checks that a committed send survives this callback and
releases its final observer reference.

The [proof](../crates/ritsu/proofs/actor.rs) composes the actual queue,
admission and publication transitions with linear request and response
payloads. A client checks one accepted or rejected request across a seal,
early cancellation, late discard, abandonment and successful consumption.
The negative control rejects returning a receipt for a rejected message. [Loom](../crates/ritsu/loom/tests/actor.rs) races
reply and caller cancellation. [Miri tests](../crates/ritsu/tests/actor.rs)
cover independent callers, out-of-order replies, admission cancellation
and inbox drop. Reply identity across unbounded histories, actor progress
and fair scheduling are outside the proof.

## Communication comparisons

Run `cargo run --release --locked --manifest-path perf/Cargo.toml --bin messages`.
The [samples](../perf/messages.csv) alternate engine order after one
warmup. Each row reports the median of twelve batches of 16,384
same-thread transactions with direct polling and instrumented allocation
counts. The priority transaction processes sixteen messages.

| Transaction | Ritsu ms | Comparator ms | Allocations per batch, Ritsu / comparator |
| --- | ---: | ---: | ---: |
| One pending one-shot receive | 1.249 | Tokio 0.507 | 16,384 / 16,384 |
| One actor request and reply | 1.626 | Tokio MPSC and one-shot 1.473 | 16,385 / 16,385 |
| One waiting sender then match | 1.674 | Tokio MPSC plus acknowledgement 1.516 | 2 / 16,385 |
| 1 KiB write, read and compare | 1.212 | Piper 1.320 | 0 / 0 |
| Sixteen priority messages with ties | 17.359 | Tokio MPSC then heap 10.680 | 32,769 / 1 |

The acknowledgement only approximates rendezvous on this successful
path. The heap comparator collects a known batch before serving any
message. Neither protocol establishes equivalent cancellation or
concurrent priority semantics. Piper can yield voluntarily and is
repolled directly. Real executor fairness and remote wake costs are
excluded. Piper is a direct dependency only in the performance workspace.
The Linux runtime dependency check passed. One-shot lock traffic and
priority map allocation are follow-up performance targets.

## One-shot lock consolidation

The [one-shot endpoints](../crates/ritsu/src/channel/oneshot.rs) now share one
mutex containing the publication slot and one optional waker.
The slot transitions are still generated from verus-memory and the
observer transitions still come from verus-async. The wrapper unregisters
on a terminal take and releases the receiver handle, avoiding redundant
cleanup at Drop. All cloned and retired observers cross the lock boundary
before callbacks or disposal. Notification catches a panic even during
sender abandonment. A throwing callback can still prevent progress.

The temporal registration client checks all three
[combined transitions](../crates/ritsu/src/channel/oneshot_steps.rs).
The receiver prepares a waker before locking. With no budget, a terminal
slot stays untouched. The receiver retains its endpoint, releases the
mutex, retires the unused waker under panic isolation and wakes itself.
An empty slot still takes the new registration and does not self-wake.
The simulator can explicitly bypass the quota. The session's `budget_poll`
proves these ownership cases, treating this deferral as a stutter. Eventual
progress assumes a new poll with budget. The thread-local budget, waker
implementation and mutex remain trusted. A Loom race checks both sender
outcomes and the two possible owners of the old registration.

An admitted poll refines registration followed by a pending check or a
terminal check with cleanup. Each send or abandonment resolves the slot
and claims its observer. The two abstract cuts cannot be interleaved
inside the critical section. A failed late send returns the payload.
The existing temporal mutation and slot mutation both fail their
postconditions. The blocking and E2E clients continue to verify.
The Loom cases now use these same combined bodies and include
cancellation racing publication. Public Miri tests include abandonment
during unwinding with a panicking observer.

In the [repeated messages run](../perf/messages-fused.csv), pending
one-shot transactions fell from 1.249 to 0.550 ms per 16,384 calls
(Tokio 0.507 ms). Requested bytes fell from 64 to 56 per pair, with
one allocation throughout. Actor calls fell from 1.626 to 1.243 ms
(Tokio 1.371 ms in the second run). These local results do not measure
cross-thread or executor latency.

## Coalesced Parker publication

The [iRC11 client](../crates/verus-memory/irc11/park.rs) reuses the
atomic queue's proof for adjacent read-modify-write operations. Every
Release swap in a consecutive run of publishers contributes its thread
view to the Acquire that consumes the signal. This covers fast claims
and the final swap after sleeping. A publisher immediately following
a waiting registration observes WAITING, and the next sees SIGNAL.
The proof checks 17 items including imports. Substituting a relaxed
final operation with `--cfg park_relaxed_control` fails the assertion
that the consumer observes each publisher's starting view.

[Loom](../crates/ritsu/loom/tests/parker.rs) checks an earlier payload
through a coalescing Release swap followed by the actual consumer claim,
before joining the producer. The source-to-iRC11 mapping, modification
order selection and condition variable progress remain assumptions.

## Unwind during notification

A selected wake from guard release, grant cancellation or pipe drop
preserves an in-flight panic. During ordinary execution, single callbacks
can still propagate failure. A detached broadcast attempts all callbacks
and resumes the first failure only if the thread was not unwinding.
Secondary failures are discarded through the same bounded isolation
helper as blocking work. A hostile secondary payload destructor cannot
skip the remaining callbacks. Arbitrary nested destructor failures,
panic hooks, abort-on-panic builds and eventual callback service remain
outside this guarantee.

The [listener client](../crates/ritsu/proofs/listener.rs) checks selection
of the retained payload and linear recovery of two distinct failures (18
items with imports). [Miri tests](../crates/ritsu/tests/primitives.rs)
exercise an outer panic during a broadcast and permit return, and a
secondary callback whose panic payload panics when dropped.

## FIFO service with live ownership rights

The [ownership temporal client](../crates/verus-async/temporal/ownership.rs)
uses the same lock return, poll and cancellation clients that establish
the Mutex and Semaphore ownership invariants. A queued target's position
counts strictly earlier physical keys. An absent live key means a
reserved grant. Polling the reserved owner consumes the grant.
Cancelling any other selected owner immediately forwards service while
the target is queued. A pending cancellation can remove a predecessor
or leave the rank unchanged. Arrivals and waker refresh cannot increase
the rank. The client's 90 verified items include imports. Counting the
target as its own predecessor fails the rank proof.

The [Notify client](../crates/ritsu/proofs/notify.rs) separately tracks
published, consumed and merged counts. Outstanding rights absent from
the physical queue count as reserved signals. With stored credit,
these four categories account for all publications. A redirected grant
can merge only with an existing stored signal. The same accounting
covers initially raised auto-reset events and nonblocking consumption.

Weak fairness requires service while the target waits and eventual
repoll of a selected live target. FIFO order cannot force a holder to
release or another task to publish a signal. The proofs still require
a trace of correctly synchronized calls, unique ticket ownership, no
counter exhaustion and eventual callback delivery.

## Live listener progress

The [listener temporal client](../crates/verus-async/temporal/listener.rs)
tracks physical registration keys and one listener ticket. A fresh
registration cannot overtake it. Other cancellations never add a
predecessor. Actual minimum extraction and broadcast detach both reduce
the rank while the target remains in the map. Replacing the waker
preserves rank. Polling an absent ticket consumes the final observation
step and installs the ready sentinel.

Under weak fairness for notification while pending and repoll after
detachment, a listener retained by its caller eventually reports Ready.
The verifier checked 25 items including imports. Letting notification
leave its selected key in place fails the rank proof. The claim requires
a serviceable stream of notifications until selection, and assumes
correct mutex serialization and actual callback delivery. It does not
require the publisher to continue after the tracked ticket is detached.

## Parker sleep and timeout progress

The [temporal Parker client](../crates/verus-async/temporal/parker.rs)
covers one active park. The consumer holds the sleeping mutex from its
final WAITING check until atomic condition-variable enrollment. A wake
that publishes during this interval cannot retire its notification
obligation before enrollment. The model allows coalescing, spurious
returns and timeout racing publication. The final swap returns success
exactly when it consumes a signal. A later signal belongs to a new park.
Allowing notification during the protected interval breaks inductiveness
(14 verified items including imports before mutation).

After publication or expiry, progress requires weak fairness for
releasing the mutex into the wait, resumption by notification or timeout,
and finishing a runnable check. The proof does not assume an unpark
will happen or establish a real-time bound. The atomic cuts use SC
permissions. The separate iRC11 lemma covers release-sequence visibility.
The standard condvar, mutex behavior, clocks and scheduler remain trusted.

## Physical retry coverage and endpoint cleanup

The [delivery proof](../crates/ritsu/proofs/delivery.rs) establishes
retry coverage from the actual FIFO length, pending maps and live future
rights. It does not take the number of retries as input. An outstanding
retry is a live identity absent from its side's map. Initially both sets
are empty. Send and receive preserve coverage on both sides, including
spurious polls, re-registration after interference and selection of the
next writer on an eligible commit. Cancellation removes its own right
and can transfer an eligible retry only to the oldest peer. A full
io_uring inbox exchanged for an empty batch starts the same writer chain.

The [runtime close transition](../crates/ritsu/src/retire_fifo.rs)
distinguishes graceful sealing from final consumer drop. The shared
[close operation](../crates/ritsu/src/close_channel.rs) transfers both
registration maps only on the first seal, selecting every waiter. Repeated
seals cannot have pending registrations. Swapping the two returned batches
fails the delivery postcondition. Later
destruction still transfers the entire undrained suffix for disposal
outside the lock. The proof checks the exact sequence and follows a
linear payload through graceful close, optional draining and final
destruction. Requiring a fresh seal before disposal breaks its contract.
[Loom](../crates/ritsu/loom/tests/retry.rs) races both closure paths with
a sender. [Miri](../crates/ritsu/tests/native_sync.rs) checks reentry from
destructors after only a prefix was consumed.

The [temporal client](../crates/verus-async/temporal/permit.rs) now
projects selected sends and receives, physical cancellation forwarding
and dual-map closure directly from these cuts. The delivery and temporal
clients verify 59 and 96 items respectively, with overlapping imports.
The role projection below checks queue selection and preserves live
identities. Rust wrappers still establish the initial association between
a fresh future and a specific channel and serialize each operation. Conditional
progress assumes finite interference, eventual service while queued and
repoll after selection. It does not cover a forgotten future or a caller
that never yields.

## Endpoint ownership and cold construction

A single sender or receiver embeds its side directly. Only cloneable
sides allocate a shared owner for last-drop detection. All endpoint
handles still occupy one pointer on the measured x86-64 target. The two
compile-fail examples exercise the public single-side clone restrictions.

The [endpoint witness](../crates/ritsu/proofs/endpoints.rs) checks
arbitrary finite histories with one initial owner per side. It separates
final reference release from the destructor acquiring the queue lock.
A surviving sender may commit in that interval. Graceful closure retains
accepted payloads and the final reader collects exactly the undelivered
suffix, including commits during that interval. The production FIFO
operations and two shadow atomic counters verify in 61 items including
imports. Changing receiver cleanup to graceful seal fails verification.
The counters describe valid ownership histories. The proof trusts Rust
borrows, Arc, destructor invocation and serialization at each queue cut.
Completing pending destructors in the final check assumes they obtain the
lock. [Loom](../crates/ritsu/loom/tests/retry.rs) also races an actual
last modeled Arc drop against a direct reader destructor.

The [benchmark](../perf/src/bin/endpoints.rs) alternates engine order.
Each cell is the median time in milliseconds for 65,536 operations across
12 rounds after warmup, with capacity one and allocation instrumentation
enabled. Compare the [baseline](../perf/endpoints-before.csv) and
[inline sides](../perf/endpoints.csv) on the same development host.

| Pair | New pair allocations | New pair bytes | Construct and drop | First transfer including construction | Warm transfer |
| --- | ---: | ---: | ---: | ---: | ---: |
| SPSC | 3 → 1 | 240 → 192 | 10.205 → 8.747 | 12.104 → 10.339 | 0.874 → 0.829 |
| MPSC | 3 → 2 | 240 → 216 | 10.379 → 9.806 | 12.004 → 11.087 | 0.871 → 0.822 |
| MPMC | 3 → 3 | 240 → 240 | 10.481 → 10.704 | 11.869 → 11.979 | 0.874 → 0.842 |
| async-channel | 5 → 5 | 1056 → 1056 | 9.316 → 9.087 | 11.058 → 10.885 | 1.851 → 1.858 |

The MPMC ownership layout is unchanged. Local trials with per-side
counters inside the shared state roughly doubled MPMC pair clone time.
A lazy group allocation increased handle size. Both trials were dropped.

## AtomicWaker generations

The [temporal registration client](../crates/verus-async/temporal/registration.rs)
also checks a standalone observer without a one-shot payload. The actual
register and claim bodies transfer an observer out of its slot. A linear
resource witness recovers that observer after any finite sequence of
subsequent replacements and claims. Every successful registration counts
as a new generation, including repeated clones of the same waker.
Changing a claim to ignore the observer fails the postcondition.

Each generation eventually leaves the slot if it receives service.
Under fair completion of detached work it is either handed to a caller,
retired by replacement, or dispatched. A generation that is neither taken
nor replaced before a fair wake receives the callback. The theorem trusts
dispatch after unlock and callback termination. A never-signaled slot
can remain occupied indefinitely. Native tests reenter the same slot
from both wake and final observer destruction. Loom races replacement,
take and dispatch and checks exact conservation of both generations.

## Blocking receive and shutdown

Single-item blocking receivers and the io_uring batch inbox use one
[enrollment protocol](../crates/ritsu/src/sleeper_steps.rs). The receiver
checks the FIFO and close flag under the queue mutex. A thread that waits
counts as a sleeper until reacquisition, including a thread that has been
notified and is still waiting for the lock. A successful push schedules
one notification whenever that count is positive.

The [temporal proof](../crates/verus-async/temporal/sleepers.rs)
distinguishes threads blocked on the condition variable, threads ready
to reacquire, and notifications owed by a sender after unlock. While
open and with a blocked thread, the number of buffered items is bounded
by pending notifications plus resumptions. An asynchronous competitor
can remove items, a notification can arrive late, and a spontaneous
resumption can rejoin an empty queue. Omitting the push notification
breaks this invariant. In a quiescent state with no outstanding
notifications or resumptions, sleepers imply an empty open queue.

After the first seal, the broadcast reaches every remaining sleeper.
Each resumption drains one item or a batch, or observes closure.
No receiver can rejoin. Under fair broadcast delivery and resumption
all sleepers leave, even with competing drains. This relies on the
condition variable's atomic wait protocol, accurate accounting, a
representable live thread count, and lock reacquisition. Individual
open-channel service still depends on competition and thread scheduling.

[Loom](../crates/ritsu/loom/tests/retry.rs) covers two condition-variable
receivers, a sender, and close. A platform-independent unit test
runs both production receive paths against one inbox without requiring a
ring. It verifies that both sleepers exit and that each value is delivered
once. Strict-provenance Miri also executes this test.

## Batch receive and blocking worker comparison

All channel topologies expose `recv_batch_blocking(&mut VecDeque<T>)`
for dedicated threads. The call waits for readability and exchanges the
entire FIFO with an empty caller buffer. A nonempty destination panics
before acquiring the queue lock. Draining the returned deque allows both
allocations to be reused. The size of the batch follows queue occupancy
and may exceed the initial destination capacity. A closed queue with
items still yields them before returning `RecvError`. The io_uring worker
uses this same API.

[Blocking receiver samples](../perf/src/bin/blocking_receivers.rs) use
16,384 timestamped messages from one or four asynchronous producers.
Each producer uses an independent LocalExecutor with the same cooperative
driver across all channel implementations. The blocking receiver validates
per-producer order. Timing includes the start barrier and ends at the final
validated item. Allocations include first use of each queue and receiving
buffer. Each timestamp precedes sending, so latency includes backpressure.
Batch samples use the native swap, Tokio blocking_recv_many or async-channel
blocking receive followed by try_recv up to capacity. The reference drain
can include arrivals after its initial receive.

Medians over eight rotating rounds after warmup on a shared AMD EPYC 9V74
host with Rust 1.101.0 release and allocation instrumentation. The table
shows capacity 64 with four producers. The [five-CPU run](../perf/blocking-receivers.csv)
uses taskset on CPUs 0 through 4, and the [single-CPU run](../perf/blocking-receivers-one.csv)
uses CPU 0. Raw rows include capacity one, one producer, p50 through p99.9,
maxima and batch counts.

| Worker | Five CPUs ms | p99 µs | Allocations | One CPU ms | p99 µs |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ritsu single | 12.488 | 322.949 | 2 | 4.386 | 44.722 |
| Ritsu batch | 5.195 | 32.084 | 3 | 3.389 | 37.471 |
| Tokio single | 12.836 | 341.631 | 4 | 8.366 | 87.512 |
| Tokio batch | 4.652 | 50.584 | 5.5 | 2.814 | 35.474 |
| async-channel single | 9.859 | 207.961 | 1518.5 | 6.753 | 92.229 |
| async-channel drain | 5.563 | 174.641 | 1249 | 5.957 | 69.605 |

Keep batching explicit. With one producer and one CPU at capacity 64,
Ritsu batch took 5.815 ms versus 5.325 ms single. Single-item transfer
on five CPUs at that capacity was slower than both references with one
producer. Profile lock contention for this workload before changing
scheduling. Capacity-one results fluctuate with placement and adaptive
probing. These samples do not establish a production latency bound.

## Semaphore ownership through delivery and retirement

The [lease client](../crates/ritsu/proofs/lease.rs) connects the
[production pool-reference moves](../crates/ritsu/src/primitives/lease_steps.rs)
to ticket and free-count changes. A pending acquisition keeps its pool
reference. A granted one clears the future and arms a temporary owner
before observer disposal. Normal return transfers the same reference into
the permit and disarms rollback. If disposal unwinds first, the armed guard
returns the credit. Moving a pending future's reference fails verification.

The [holder client](../crates/ritsu/proofs/holders.rs) derives the live set
and held count from two concrete witness maps for future owners and
temporary or exposed permit owners. These maps add no runtime storage.
Fresh polling, re-polling, immediate acquisition, cancellation and release
preserve capacity. A draining client releases all owners, then cancels all
remaining futures including those that already hold grants. Each iteration
removes a handle. At exit the pending map is empty and free equals capacity.
A linear resource witness recovers the original pool handle after release.
The client verifies 50 items with imports.

The proof assumes non-reused active owner keys and accurate correspondence
between witness slots and Rust handles, including invocation of destructors.
The selected rollback witness uses consecutive critical sections. The holder
invariant permits intervening operations while the grant is staged. Loom
races rollback with cancellation and checks the final grant. A native and
Miri unit test injects unwind into an armed delivery and checks that the next
waiter receives exactly one permit. Leaking a permit can still prevent
drainage. This proof applies to a fixed-capacity semaphore. Notify uses
separate coalescing accounting.

The [delivery client](../crates/verus-async/temporal/credit_calls.rs)
can connect observer retirement to either exposing the permit or
returning the same charge and forwarding the next observer. The proof
models disposal failure as an adapter result. Rust unwinding, destructor
entry and the adapter’s isolation of secondary failures remain external.
The two cases share one temporal rank, with an earlier outstanding
selection notification still owed after disposal. The complete permit
and notification clients now consume the unused observer through the
production adapter selector. An intervening signal publication remains
stored if the adapter reports failure, with the returned charge counted
as a merge. A delayed selection callback can still fail after the permit
has been returned.

## Mutex guard histories

The [guard client](../crates/ritsu/proofs/guard.rs) checks arbitrary finite
sequences of try-lock, polling, cancellation, mutation and guard release.
An executable map indexes the live future rights. The protected resource
is placed in exactly one of the mutex slot and the current guard. The
[production return body](../crates/ritsu/src/sync/guard_steps.rs) empties
the guard before handoff. Returning without restoring the payload breaks
the contract. A linear permission authorizes replacement only through the
guard, and discharged values followed by the final value reproduce the
sequence of accepted writes starting with the initial payload.

The client returns any final guard and cancels each surviving future.
After finite cleanup no reservation remains and the linear permission
is consumed to recover the last payload. The check covers 38 items with
imports. It assumes faithful future keys, serial queue cuts and actual
guard destruction. Requests to poll a missing ticket or advance after
ticket exhaustion are excluded. The native and Miri unwind tests mutate
the guard, fail a callback, cancel the selected future and check the
successor's payload. Loom uses the same return body during the race with
cancellation and late registration.

## Composed RwLock turnstile

The [turnstile client](../crates/ritsu/proofs/turnstile.rs) instantiates
the semaphore holder proof at capacity one. An active reader or writer
owns the sole gate slot. A concurrent acquisition may queue, refresh or
cancel while a writer drains prior readers, but cannot acquire another
slot. A successful turn carries its original read or write request.

The client checks arbitrary finite interleavings of gate polls, immediate
attempts, cancellations, reader admission, physical reader release, delayed
reports, writer registration, mutation and release. A pending observer
requires a live writer turn. Admission to mutation requires a sole
physical reference and exclusive ownership of the protected value.
Reader and writer release restore the gate only after their respective
admission or cleanup steps. Writer destruction uses the same checked
return body as Mutex. Cleanup consumes the final base reference and
the linear permission for the protected value. Prematurely returning
the gate while a registered writer waits violates the loop invariant.

The 79 checked items include the imported semaphore and drain witnesses.
The physical count is a shadow atomic. The client assumes faithful Arc
lifetime events, representable counts and serialized critical sections.
It checks safety through the gate. The independent FIFO and drain
progress theorems require fair release, reader retirement and repoll.
Native and Miri tests cancel a waiting writer, admit a queued reader,
drain two readers, then unwind the next writer with a failing callback.

## Writer service from first registration

The [writer progress client](../crates/verus-async/temporal/writer.rs)
links FIFO gate service and [reader retirement](../crates/verus-async/temporal/drain.rs)
under one rank. A first poll places the writer behind the physical
registration set or acquires the gate immediately. Other cancellations,
release, re-poll and acquisition project from the same capacity-one
lease transitions. A later arrival cannot increase the prefix rank.

Reader population may increase before gate acquisition. The prefix rank
therefore reserves enough space for the maximum representable reader
counts. Removing that allowance fails the rank-decrease check. After
acquisition the first exclusive probe either finishes or transfers to
reader retirement. Physical releases and delayed reports each decrease
the rank. Selection, registration of the draining observer and its final
recheck use the same observer and reserve bodies as the runtime.

The combined drain client verifies 68 items with imports. Progress
requires a noncancelled target, fair service of the current phase,
eventual repoll after selection, reader retirement and completed callbacks.
A leaked read guard or a stalled holder of the gate violates these
assumptions. The proof does not impose an elapsed time bound.

## Reader fast path and contention tails

A free read turn permits the semaphore mutex to cover both the gate
check and the internal reader clone and reference increment. The lock
order is gate then data. Guard return releases data before the gate
permit drops. No user callback runs in this interval. At capacity one
the [turnstile proof](../crates/ritsu/proofs/turnstile.rs) establishes
that an available gate implies no queued, reserved or owned permit.
Taking and returning a permit here leaves both maps and counters unchanged
and produces no wake. An always-open check fails verification. Loom
races immediate reader admission with a selected and active writer.

The [benchmark](../perf/src/bin/lock_contention.rs) starts four threads,
each with an independent LocalExecutor and 2,048 timed acquisitions.
Mutex updates a common counter. RwLock uses three readers and one writer.
Semaphore uses one owned credit and checks exclusive access with an
atomic counter. Each acquisition latency includes suspension and repoll.
Timing includes the synchronization barriers and excludes thread startup,
sample allocation, sorting and teardown. The [raw runs](../perf/lock-contention.csv)
include p50 through p99.9, maxima, worst thread p99 and allocation traffic.

The table reports medians over 24 samples per cell on a shared AMD EPYC
9V74 with Rust 1.101.0 release. Each of three paired runs rotates engines
and drops warmup round zero. The middle run reverses binary order. Affinity
limits all threads to CPUs 0 through 3 or to CPU 0 alone. Single-CPU samples
often finish within one time slice and have little actual contention.

| Case | Four CPUs ms | Acquisition p99 µs | Allocations | One CPU ms |
| --- | ---: | ---: | ---: | ---: |
| Mutex Ritsu | 65.763 | 59.635 | 1 | 0.509 |
| Mutex Tokio | 65.297 | 63.130 | 0 | 0.660 |
| Mutex async-lock | 1.630 | 2.859 | 517 | 0.522 |
| RwLock Ritsu before | 68.642 | 69.119 | 1 | 0.627 |
| RwLock Ritsu free turn | 67.740 | 67.587 | 1 | 0.564 |
| RwLock Tokio | 26.154 | 20.927 | 0 | 0.646 |
| RwLock async-lock | 1.510 | 0.721 | 2196.5 | 0.620 |
| Semaphore Ritsu | 66.022 | 64.677 | 1 | 0.573 |
| Semaphore Tokio | 64.740 | 59.249 | 0 | 0.724 |
| Semaphore async-lock | 2.248 | 13.475 | 567.5 | 0.587 |

Keep the free-turn path for the single-CPU and low-contention benefit.
The four-CPU change is small relative to host noise. Serialized FIFO
handoffs remain expensive on this short critical section. The reference
locks have different admission policies. Evaluate group admission for
adjacent readers while preserving the first queued writer's position.

## Opt-in local handoff probing

`LocalExecutor::run_until` retains immediate blocking. Dedicated workers
can call `run_until_with_spin_budget(future, 128)` to allow up to 128
relaxed hint loads in an idle episode before blocking. The probe releases
the queue mutex. A publisher that sees probing sets the hint. One that
sees a parked owner notifies the condition variable. Both the root and
the ready task queue are rechecked under the mutex before sleeping.
Thirty-two consecutive misses disable probing until the 16,384-step
counter wraps. The backoff applies within one driver invocation.

The [executable client](../crates/ritsu/proofs/root_probe.rs) checks that
a backed-off episode needs no samples. Even arbitrary stale observations terminate
within budget and cannot change root priority or remove a task ahead of
a ready root. Ignoring task readiness fails the recheck postcondition.
[Loom](../crates/ritsu/loom/tests/root_probe.rs) covers root and child
publications and backed-off sleep through the miss counter rollover.
The [release helper](../crates/ritsu/src/notify_steps.rs) consumes the
publisher guard and then the owned wake handle before the parked
owner is notified. Verus checks transfer to a one-shot callback and
Loom exercises the delayed notification. Rust destruction of the
guard and OS wake delivery remain trusted. [Miri](../crates/ritsu/tests/root_probe.rs)
executes repeated remote wakes with zero, one and 128 probes. The OS wait
protocol, mutex exclusion and eventual scheduling remain assumptions.

[Raw timings](../perf/root-wait.csv) and [process CPU](../perf/root-wait-cpu.csv)
compare budgets zero and 128 in four paired runs with alternating order.
Use [root_wait](../perf/src/bin/root_wait.rs) with arguments `handoff 128`
or `sparse 128`. The [lock benchmark](../perf/src/bin/lock_contention.rs)
takes `--native-only` and reads `RITSU_PROBE_BUDGET`. Host and affinity are
as above. Wall times below are medians after discarding round zero.
CPU medians include startup and warmup in each process, measured via
the sum of user and system time from RUSAGE_CHILDREN.

| Workload | CPU affinity | Per round ms, 0 → 128 | Process CPU ms, 0 → 128 |
| --- | --- | ---: | ---: |
| 8,192 remote handoffs | 0–3 | 147.133 → 2.735 | 522.945 → 86.025 |
| 128 waits at 1 ms spacing | 0–3 | 144.984 → 142.831 | 33.105 → 28.145 |
| 8,192 remote handoffs | 0 | 13.199 → 13.612 | 69.605 → 71.005 |
| 128 waits at 1 ms spacing | 0 | 138.091 → 138.174 | 14.300 → 18.405 |

Handoff timings are highly placement-dependent. On CPUs 0–3 the mixed
lock benchmark used 1,394.700 → 1,336.475 ms of process CPU. Mutex p99
improved from 62.089 to 52.254 µs while RwLock p99 increased from 63.621
to 65.243 µs. Keep probing off by default, particularly for single-CPU
or infrequently woken drivers.

## Failure retirement listeners

A monitor owns an Event registration and never owns the ring's pending
payload. The [retirement client](../crates/ritsu/proofs/retirement_wait.rs)
checks the terminal report cuts before enrollment, before the second
snapshot, before polling and after arming. A second monitor independently
withdraws before or after detachment. Both observers return through
separate linear permissions. The [Loom race](../crates/ritsu/loom/tests/wait_map.rs)
checks that cancellation cannot consume the surviving terminal notification.

The [delivery theorem](../crates/verus-async/temporal/retirement.rs)
ranks a pending monitor by physical slots plus earlier registrations
plus four effective turns for publication, detachment, target callback
and repoll. Cancelling a peer cannot increase this bound. Detaching
before poll leaves a ready ticket, including when no callback was stored.
This is a conditional progress result. Each remaining slot needs a safe
retirement witness, the status update and detach must run, callbacks
must finish or unwind, and the consumer must be polled. The standard
ordered iterator, lock scheduling and lazy event publication remain
trusted. The rank gives no wall-clock limit for a stalled kernel.

## Linux failure notification

The [failure proof](../crates/verus-async/temporal/driver.rs) projects
terminal detach and repoll through the inline Event head and overflow
tree. A registration after the terminal broadcast is removed by the
error recheck. With `inline-readiness`, the reactor first takes the
descriptor slot, then visits the overflow batch before dispatching the
held observer. A separate rank counts every overflow entry ahead of that
held observer. The [mixed test](../crates/ritsu/loom/tests/wait_map.rs)
races an independent cancellation with these detachments and reuses
the descriptor generation. Eventual failure observation assumes fair
callback traversal and repoll. No guarantee follows for successful I/O
that never becomes ready.

## Channel future roles

A [subscription](../crates/ritsu/src/channel/retry_role.rs) stores the
ticket inside a type carrying its queue direction. The same direction
controls readiness, hint probing, queue routing and Drop. A reader and
writer may both hold ticket zero. The [Verus client](../crates/ritsu/proofs/roles.rs)
checks that the returned mutable reference updates only the requested
queue. Reversing the route breaks its postcondition.

For each channel and direction, an ownership map assigns a future
lifetime to each live ticket. Its domain is the live set used by the
delivery proof. Polling preserves the association, consumes it, or
replaces a selected ticket with a fresh one. Completing or dropping
a subscription removes its right. The proof preserves the exact ticket
of every other associated future. The [Loom suite](../crates/ritsu/loom/tests/retry.rs)
also races equal ticket numbers in different directions. Fresh lifetime
naming, initial channel association, lock boundaries and eventual Drop
remain assumptions. The concrete future below now stores these fields
directly.

Nine measured capacity-one runs after warmup alternated release binaries
with 16,384 messages using `channels`. Single-core median elapsed time
before and after was 30.68 and 31.12 ms for SPSC, 41.44 and 41.35 ms
for MPSC and 53.52 and 52.63 ms for MPMC. Median process CPU stayed
within 0.1 ms in all three. Four-core medians varied more widely and
serve only as regression checks.

[Subscription Drop](../crates/ritsu/src/channel/drop_retry.rs) uses the
same cancellation branch as the delivery proof and Loom. Removing a
registration returns its observer. Losing to selection can transfer one
eligible retry under the same lock. Removing this second selection from
the executable branch breaks the physical retry coverage postcondition.

## Concrete send and receive futures

SPSC, MPSC and MPMC now poll one private subscription containing the
[actual suspended fields](../crates/ritsu/src/channel/suspension.rs).
A send retains its message and a receive retains a unit token. A
ready first attempt needs no waker clone. A failed first check unlocks
before cloning the waker, then rechecks under the registration lock.
Every grant spends one budget unit, including a retry after selection.
Exhaustion defers a grant without consuming its payload or withdrawing
its ticket. A blocked operation still installs the current observer.
The [quota proof](fair-queue.md#cooperative-quota) covers the preview
and the observer disposition. An unrelated wake cannot cause an
unselected waiter to take the fast path.

The [Verus client](../crates/ritsu/proofs/suspension.rs) checks payload
initialization and transfer, the typed queue route and the retry cut.
A linear allocation follows an unsuccessful first attempt, selection,
loss to a competing sender, fresh registration and selection, then
either commitment or cancellation. The proof checks the internal
transaction and leaves Rust's pinning, callback vtables, Drop scheduling
and lock semantics trusted. No pinned projection of the message escapes.
The [native test](../crates/ritsu/tests/native_sync.rs) exercises a
1 KiB message containing PhantomPinned, cancellation, repeated pending
polls and one destruction per message. [Loom](../crates/ritsu/loom/tests/retry.rs)
races a selected send with a newcomer using the same state transitions.

Measured with `size_of_val` on Linux x86-64, the public send future for
a byte shrank from 144 to 64 bytes, for usize from 160 to 64 bytes and
for `[u128; 16]` from 928 to 320 bytes. Receive shrank from 128 to 64
bytes for all three. These are compiler-dependent measurements.

The [channels harness](../perf/src/bin/channels.rs) accepts an optional
`RITSU_CHANNEL_CPUS=2,3,4,5,6,7,8,1` on Linux. Workers use procfs and
taskset before the start barriers. Producers take the first CPUs, then
consumers, wrapping when the list is shorter than the worker count.
A process mask alone allows peers to migrate onto the same CPU.

For the concrete future comparison, both release binaries ran with
identical worker pinning and capacity one, 16,384 messages, alternating
order and 27 measured pairs after warmup. Elapsed time excludes setup.
Process CPU includes setup, pinning and teardown. The single-core column
uses a separate nine-pair trial with the whole process on CPU 2.

| Topology | Single CPU ms before → after | Pinned workers ms before → after | Pinned process CPU ms before → after |
| --- | ---: | ---: | ---: |
| SPSC | 31.034 → 29.877 | 1.712 → 1.711 | 6.470 → 6.127 |
| MPSC | 42.665 → 41.466 | 95.475 → 85.318 | 176.400 → 172.351 |
| MPMC | 53.109 → 52.889 | 65.601 → 69.836 | 130.949 → 137.065 |

The pinned MPMC case remains a follow-up. Its median p99 rose from
83.5 to 94.6 microseconds and the new code won 12 of 27 elapsed pairs.
Suppressing probes when older waiters were present caused large
multi-producer regressions and was discarded. Doubling the probe limit
increased MPSC tail latency and was also discarded. Keeping the first
attempt inline and the queued path out of line left the immediate
100,000-pair comparison at 1.794 ms against 1.698 ms previously and
3.428 ms for async-channel. Treat these as single-host samples.

The [temporal retry projection](../crates/verus-async/temporal/permit.rs)
reads the suspended role, ticket and payload fields for selected send,
selected receive, spurious repoll and peer cancellation. Successful
rechecks consume both the ticket and the payload or unit token. A lost
race preserves the payload while moving the role to a fresh identity.
Cancelling a peer leaves its uncommitted payload for the destructor.
The result still requires finite barging, eventual queue service and
repoll of a selected operation. Doubling only the writer probe budget
in a separate trial increased MPSC p99 from 120 to 203 microseconds.
Doubling only the reader budget did not improve MPMC elapsed time.
The production limit remains unchanged.

## Unwinding cancellation and observer destructors

A registration can own the last reference to a user-defined Wake
implementation. Its destructor can panic even when cancellation never
calls wake. On a build with unwinding, the cancellation paths for event
subscriptions, locks, permits, cancellation tokens, groups, conditions,
pipes and channels now remove the observer under lock and retire it
outside. AtomicWaker takes its slot with exclusive access at destruction.
Normal retirement propagates the destructor panic. During an existing
unwind the shared helper isolates a second failure to preserve the first.
The [adapter selection](../crates/ritsu/src/primitives/finish_steps.rs)
and the observer, listener, permit and mutex clients verify the one-shot
`FnOnce` bound. The chosen adapter receives the owned item and determines
the return value. Detecting an active unwind, catching failures and
destroying unused captures still rely on Rust.
User message destructors keep normal Rust drop semantics. A failing panic
hook or aborting build cannot be recovered this way.

For one-shot receivers the [publication proof](../crates/verus-async/temporal/registration.rs)
establishes that a stored observer implies an empty slot after each
fused operation. Closure returns an observer or a message, never both.
A linear witness recovers the old observer, its replacement and the
response in both orders of cancellation and publication. This is an
ownership result. Rust unwind handling and actual destructor behavior
remain trusted and are exercised by [native tests](../crates/ritsu/tests/native_sync.rs).
The [Loom model](../crates/ritsu/loom/tests/registration.rs) checks both
orders of closure and publication.

## Contended notification handoff

The [two-driver harness](../perf/src/bin/notification_handoff.rs) uses
one executor per thread. Each request gets an acknowledgement before
the next request starts. This prevents merged revisions or permits.
VersionedEvent checks both returned revision numbers. Tokio watch carries
the revision as a u64 and checks it after each change. Each Barrier
exchange consists of two consecutive two-party meetings and checks the
combined leader count. The executor and the primitive implementation
vary independently.

Build `cargo +stable build --locked --release --manifest-path perf/Cargo.toml --bin notification_handoff`.
Run `perf/target/release/notification_handoff` with
`RITSU_HANDOFF_CPUS=2,3` for separate workers and
`RITSU_HANDOFF_CPUS=2` to share a CPU. Each sample warms up 128 exchanges,
then measures 2,048 exchanges, excluding executor construction and thread
startup. The [raw data](../perf/notification-handoff.csv) includes round
zero. The table excludes it and reports medians across eight alternating
rounds. Entries give total milliseconds and per-round p99 microseconds.

| CPU placement | Case | Driver | Ritsu primitive | Tokio primitive |
| --- | --- | --- | ---: | ---: |
| Separate | Revision | Ritsu | 39.842 / 46.75 | 41.092 / 41.28 |
| Separate | Revision | Tokio | 40.133 / 44.45 | 40.138 / 46.49 |
| Separate | Notify | Ritsu | 41.546 / 52.86 | 39.626 / 35.97 |
| Separate | Notify | Tokio | 41.568 / 39.85 | 40.159 / 40.90 |
| Separate | Barrier | Ritsu | 39.961 / 51.47 | 40.181 / 49.28 |
| Separate | Barrier | Tokio | 41.070 / 39.82 | 40.087 / 40.08 |
| Shared | Revision | Ritsu | 3.636 / 1.98 | 4.952 / 5.24 |
| Shared | Revision | Tokio | 4.000 / 2.31 | 5.064 / 5.50 |
| Shared | Notify | Ritsu | 3.616 / 1.99 | 3.485 / 1.98 |
| Shared | Notify | Tokio | 3.879 / 2.20 | 4.007 / 2.31 |
| Shared | Barrier | Ritsu | 6.740 / 4.23 | 6.378 / 4.08 |
| Shared | Barrier | Tokio | 6.957 / 4.45 | 7.948 / 6.45 |

CPU placement dominated the small implementation differences in this
single-host run. Notify on separate CPUs had a higher p99 under the
Ritsu driver. These results measure handoff latency and cannot establish
broadcast fanout, fairness under cancellation or sustained throughput.

### Deferred listener storage

VersionedEvent, watch, broadcast, priority channels and Phaser allocate
each internal event queue on the first failed condition check. The wait
borrows its queue, so registering does not increment an Arc count. The
public Event and WaitQueue retain owned listeners and immediate registration.
A missed notification during initialization is safe only where the caller
checks the condition again under the publication mutex. That check either
observes the change or establishes a happens-before edge from the registry
initialization to a subsequent publisher. A competing consumer can also
take the available resource first, in which case sleeping remains correct.

The listener temporal proof separates initialization from enrollment.
After an unseen revision or close before recheck, the cursor reaches Done
under weak service fairness even if the publisher skips queue access.
Loom models OnceLock visibility with release and acquire on a separate
flag and executes the registration, refresh, cancellation and detach
operations. The standard library's OnceLock implementation and mutex
synchronization remain trusted.

The release `fanout` benchmark constructs, uses and drops each pair on
CPU 2 without suspension. Counts and requested bytes are per operation.
Times are median milliseconds for 16,384 operations across twelve rounds
after warmup. Watch and broadcast compare immutable Arc snapshots.

| Case | Eager allocations / bytes | Deferred allocations / bytes | Eager ms | Deferred ms | Tokio allocations / bytes | Tokio ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Revision | 3 / 200 | 2 / 80 | 1.246 | 0.836 | — | — |
| Watch | 6 / 312 | 5 / 192 | 2.355 | 1.821 | 3 / 400 | 3.803 |
| Broadcast | 5 / 312 | 4 / 192 | 2.136 | 1.636 | 3 / 192 | 1.480 |
| Priority | 6 / 760 | 4 / 520 | 2.690 | 1.557 | — | — |
| Phaser | 2 / 184 | 1 / 64 | 1.123 | 0.656 | — | — |

Suspending on the same queue now pays one 128-byte allocation once per
queue. This falls inside the warmed benchmark's measurement region.
Repeated revision waits took 1.219 ms versus 1.228 ms before this change.
Repeated watch waits took 1.246 ms versus 1.223 ms. The small timing
differences on one host do not establish a sustained handoff improvement.

### Callback failures after a transfer

A successful FIFO pop removes a value before it wakes a blocked writer.
Allowing that writer's callback to unwind through the receiver would
destroy the value without returning it. FIFO sends and receives now
isolate each post-commit wake on unwind builds. The same rule protects
blocking and batch delivery, rendezvous matches, pipe byte counts and
unused waker destruction on terminal paths. Callback execution and
destruction stay outside collection locks. One-shot publication and
internal deferred broadcasts share this wake helper.

The [commit tests](../crates/ritsu/tests/committed.rs) force a panic in
the selected peer, then repoll it manually. They check payload identity,
FIFO and rendezvous results, and exact bytes transferred by the pipe.
A failing waker can still prevent the scheduler from repolling its task.
This change does not promise liveness with a broken executor. Explicit
FIFO close retains its separate policy of draining every observer and
resuming the first panic. User payload destructors retain ordinary Rust
panic semantics.

## FIFO history with live operations

The [channel induction](../crates/ritsu/proofs/fifo_history.rs) couples
the two physical waiting maps and their live ticket owners to the same
generic VecDeque and a history of individual offers. It applies to SPSC,
MPSC and MPMC and covers bounded and unbounded limits. Each constructor,
poll, selected retry, cancellation, batch drain and close preserves one
invariant at the mutex boundary. Private offers remain attached to their
future identity while its observer is detached. Both directions enforce
at most one outstanding ticket per live operation.

Every offered value counts toward exactly one of four totals at each
boundary — private offers, failed sends returned to the caller, cancelled
offers and accepted messages. The accepted sequence equals delivered
values followed by the current FIFO and the suffix retired by final
receiver drop. The journal specifies which exact value moves at each
step, even when the resulting counts coincide. A mutation recording
cancellation as a closed-send error failed the cancellation postcondition.

The induction uses the shared registration, dequeue, commit, forwarding,
batch and closure bodies. It assumes a fresh future identity at creation,
mutex serialization, remaining ticket space and correct invocation of the
final endpoint destructors. It tracks values moved out for destruction
and leaves user destructor behavior outside the proof.

### Linear ownership across the FIFO history

[The permission client](../crates/ritsu/proofs/fifo_rights.rs) instantiates
that induction with generic PPtr witnesses. Each pending offer owns an
initialized permission indexed by future identity. Each queued value owns
the corresponding permission at the same position in a tracked sequence.
A lost race leaves the right with its producer. A successful commit moves
it to the tail. Rejection and cancellation recover the original value,
while successful receive must consume the head permission. Batch transfer
and final discard recover all remaining permissions in order. After
closure, draining and resolving every private offer, both permission
collections are empty.

[The temporal cuts](../crates/verus-async/temporal/fifo_payload.rs) use
these same executable clients to relate a selected retry to the physical
rank and remaining interference allowance. Changing single receive to take
the tail permission failed both the correspondence invariant and the
precondition for consuming the head value.

PPtr witnesses model linear access to payloads in the verification client.
Ritsu still moves Rust values directly. This proof assumes the standard
collection contracts, exclusive access at each mutation, accurate future
identity and Rust destruction of returned values. A failing callback or
an executor that never repolls its tasks can defeat progress.

### Live future identity

The [affine handle client](../crates/ritsu/proofs/fifo_handles.rs) creates
an authoritative map for each direction and issues one tracked handle at
future construction. It derives the owner key from the handle. Two live
handles from the same registry have different keys. Even a selected ticket
absent from the physical map retains its association with a live future.

A pending poll returns a handle with the original key and the current
ticket. A terminal poll or withdrawal consumes the handle. The sender
registry agrees with both the private offer map and the tracked payload
permissions. A consumer cancellation cannot remove any of those rights.
Detaching the entire FIFO or closing it leaves pending handles valid
until their own poll or cancellation. When both registries are empty
and the closed FIFO has drained, neither pending nor queued payload
permissions remain. A stale-ticket mutation failed the registry invariant
in both directions of the correspondence.

The handles exist only in the Verus client. The runtime relies on Rust
borrowing a fixed channel, unique mutable access to a future during poll,
and Drop to withdraw a pending operation. Leaking a future can keep a
registry entry alive. The proof makes no eventual cleanup claim for
intentionally leaked operations.

### Closing all outstanding channel calls

[Post-close progress](../crates/verus-async/temporal/closed_fifo.rs)
snapshots the next identity in each direction at the instant the channel
seals. A future created later cannot enter either original set, even if
its address or its numeric ticket coincides with an earlier operation.
Closure detaches the waiting maps while preserving the authoritative
future records. Each subsequent admitted poll or cancellation removes
its own identity. A sender recovers its uncommitted value. A receiver
consumes the oldest remaining payload or sees end of stream.

The temporal action records which old operation received a turn,
independent of the resulting population. Assuming weak fairness for
turns granted to that set, the number of original operations remaining
eventually reaches zero. This post-close result has no finite barging
premise. It still assumes that pending operations are repolled past
budget admission or cancelled. A fresh ticket is needed only for a new
physical registration on an open queue. A refresh or a ready attempt
can finish even with an exhausted counter. The shared Verus boundary
client registers the last available ticket, refreshes its observer and
detaches the map before checking both a selected and an unregistered
caller. Loom races that refresh against close at the counter limit.
The retry theorem for an open channel keeps its finite interference
bound. A control that retained a serviced writer failed both the
progress argument and the concrete removal correspondence.

### Endpoint destruction and late commits

[The group proof](../crates/ritsu/proofs/endpoint_groups.rs) couples
counted endpoint membership to the same live future and payload
registries. Each direction holds one destructor right. Cloning a shared
endpoint issues a distinct member token. The final decrement transfers
the destructor right and permits a delay before the shared queue lock
is acquired. Single-sided wrappers keep a single member and require an
exclusive borrow to start another call.

The private producer and consumer groups now use one const-generic Drop
body. Its [shared policy](../crates/ritsu/src/channel/group_drop.rs)
preserves accepted values on last producer drop. Last consumer drop
returns the residual values in order, including any committed while the
destructor was waiting. The role mapping and discard rule carry contracts
on the runtime functions. A negative control reverses the role branch.
[Loom](../crates/ritsu/loom/tests/endpoint_groups.rs) runs the actual
close policy and FIFO mutations with both direct and shared groups.
The counter proof models the reference-count contract with SC atomic
permissions. Rust borrow exclusivity, Arc internals and invocation of
Drop remain trusted.

Implicit FIFO and rendezvous shutdown isolates each observer before
dropping buffered payloads. The last reader can otherwise start unwinding
from a writer's wake while a second panic from the payload destructor
aborts the process. Explicit close still visits the whole batch and
resumes the first observer failure. The shared FIFO policy verifies that
discard always selects isolation. Pipe half teardown also protects the
peer notification. A native and Miri regression forces two writer
failures followed by a payload destructor panic, and checks that the
payload failure remains observable. Multiple independent payload
destructors panicking during unwind are still subject to Rust's abort
semantics.

[The close dispatcher](../crates/verus-async/temporal/close_dispatch.rs)
carries both physical map views from the lock cut through the endpoint
proof. Given matching linear observer permissions, each turn serves the
smallest reader ticket before any writers. Each slot owns a callback. The
return step uses the shared first-failure routine. Guarded shutdown
disposes of every callback failure. Verus rejected a writer-first
control. Under fair iteration and callback return or caught unwind,
Verus-TLA proves that the detached batch drains with no observer rights
or calls in flight. This models consuming ordered iteration with repeated
minimum extraction. Iterator internals, callback execution and panic isolation remain
boundaries.

The physical observer contract now spans the full session. It starts
with empty maps, records the exact slot installed and observer returned
on registration or refresh, and preserves unrelated entries on every
poll, batch drain and cancellation. Cancelling a selected attempt can
forward one retry. The forwarded observer must match the minimum
physical ticket. This property applies independently to readers and
writers even when their ticket numbers coincide.

[The observer proof](../crates/verus-async/temporal/observer_rights.rs)
starts each session with two empty permission maps. Polling a queued
future exchanges its old observer for the fresh one. A ready poll
recovers the unused observer. Send and receive, cancellation, forwarding
and batch drain consume selected permissions from the corresponding
direction. Close transfers both maps to the dispatcher and installs a
fresh empty pair for later polls and drops. Verus rejected sending the
replaced observer to the forwarding path. The observer pointers are
proof witnesses for owned Wakers. They add no runtime allocations.

### Independent mutex clients

[The lock handle proof](../crates/ritsu/proofs/lock_handles.rs)
gives each queued or selected future a distinct ticket permission.
A poll may exchange its observer or consume its own permission and
acquire the protected value. Only new queued calls need counter
headroom. A guard holds both the unique lease for this mutex and the
linear right to its data. Other clients may poll or cancel before
return of the guard. Unlock restores the current data and consumes the
lease even when no waiter remains. A control that restored the payload
but kept the lease live failed the invariant. Rust borrows, Drop
invocation and synchronization around these checked cuts remain trusted.

[The temporal client](../crates/verus-async/temporal/lock_service.rs)
tracks the same affine ticket through peer polls, failed try-locks,
cancellation and guard return. Its rank counts earlier physical entries.
Unlock and cancellation of a selected predecessor always advance the
target. Queued repolls may stutter. Assuming an eventual unlock or
selected cancellation while queued and a target poll when selected,
the non-cancelling target obtains a guard. Counting unrelated inputs as
fair service after selection failed the rank argument. The theorem does
not force a guard holder or a stalled executor to make progress.

### Reader snapshot ownership

[Reader tokens](../crates/verus-async/temporal/reader_tokens.rs) attach
a distinct linear identity and snapshot to every admitted reader. The
client runs the capacity-one gate and both admission paths. Physical
Arc release converts the identity to a report obligation. Only that
obligation can decrement the recorded count. A writer cannot replace
the protected value while either form exists. Both retirement cuts
advance the writer rank under gate ownership. A control that kept the
released handle live failed the physical count invariant.

The atomic permission represents the Arc count under sequential
consistency. Library Arc ordering and access to a returned reference
are trusted. Writer cleanup restores the slot or claims the observer before
issuing a single-use right to release the gate. Peers can poll or cancel
and readers can retire during this interval. A control that skipped
observer withdrawal failed verification. A reentrant observer destructor
in the public tests checks that the gate stays held until cleanup ends.

Only a fresh queued semaphore acquisition needs ticket headroom.
Refresh, grant consumption and immediate acquisition still operate
when the counter reaches its maximum. Loom races a refresh of the last
valid ticket with release and checks a subsequent immediate acquisition.

### Staged semaphore ownership

[The credit handles](../crates/ritsu/proofs/credit_handles.rs) replace
caller-supplied counts with two affine registries. Each pending future
owns a ticket bound to its pool reference. When the grant is consumed,
the delivery guard holds a distinct charged identity. Commit transfers
that identity to the permit. Either an unwinding guard or a permit
destructor can consume it, exactly once. The proof allows the pool lock
to be released between staging and commit. A capacity-one client admits
a second caller during observer disposal. Both normal delivery and
unwind wake that caller and recover both pool references. Retaining the
charge during return failed verification. Rust Arc, Drop scheduling,
callback behavior and the lock surrounding each cut remain trusted.

[The delivery progress proof](../crates/verus-async/temporal/credit_service.rs)
covers arbitrary capacity, including multiple simultaneously selected
tickets. The rank counts physical predecessors, selection and observer
disposal. Other arrivals and refreshes stutter. Returning a credit
or forwarding a cancelled grant advances a queued target. Once
selected, only its own poll can stage that target's grant. Fair offers
or earlier withdrawals, target polling and eventual return or caught
unwind imply resolution. Resolution means a committed permit or a
returned credit, so this does not guarantee success when callbacks fail.
Counting stalled disposal as fair service failed the rank proof.

### Auto-reset delivery

[Signal handles](../crates/ritsu/proofs/signal_handles.rs) separate
staged deliveries from successful consumption. A failed delivery
forwards its grant or merges it with a signal already buffered. That
rollback never increments the publication count. At quiescence every
publication corresponds to a consumed signal, a merge, or the single
buffered signal. Verus rejected omitting the merge during rollback.
Loom races an independent publication with rollback after selection.
The actual AutoResetEvent test injects a panic in the disposal interval
and covers the same paths under Miri, with and without a waiting peer.

The same temporal service argument now covers both kinds of delivery.
It instantiates the polling cuts against both concrete handle clients.
A buffered auto-reset signal excludes a queued listener. Merging such
a signal cannot undo an earlier selection. A successful delivery leaves
peer ranks unchanged. A failed delivery is an offer to the next waiting
peer even when it was originally reserved for a different caller.
Treating all failed deliveries as stutters failed verification.

### Listener and observer ownership

[The live listener client](../crates/verus-async/temporal/listener_handles.rs)
issues an affine ticket for each subscription. Its
[observer permission map](../crates/verus-async/temporal/observer_map.rs)
covers the subset of tickets with registered wakers. Its physical membership combines the inline
head and overflow tree. A selected listener retains its ticket until
poll or cancellation. The detached batch owns its callbacks independently
of later queue reuse. An unpolled listener has a ticket but no observer.
Selection, withdrawal, replacement and completion return exactly the
permitted observer. Skipping a nonempty slot in ordered consumption
failed the batch invariant. The standard consuming iterator and Waker
callbacks remain trusted.

The detached listener proof now gives a strictly increasing sequence
of source tickets. Each output value matches its original ticket and
the sequence length equals the initial number of permissions. Reversing
ticket order failed both correspondence and ordering checks. The
[batch service theorem](../crates/verus-async/temporal/batch_service.rs)
covers both event and channel dispatch. A slot without an observer
does not create a callback obligation. A nonempty slot requires return
or caught unwind before the next slot can run.

### Fallible callback traversal

Event broadcast, FIFO close and local executor teardown share
[the traversal loop](../crates/ritsu/src/primitives/visit_steps.rs).
[The loop proof](../crates/ritsu/proofs/visits.rs) instantiates that
body with a consuming Vec iterator and callbacks typed as total
functions. The outcome log covers every input in order. The saved
failure is the first unguarded panic, and every secondary or guarded
failure satisfies the disposal callback's postcondition. Omitting
secondary disposal failed verification.

The runtime still streams its iterators directly. The standard
iterator adapters, stateful callbacks, catch_unwind, panic resumption
and isolation of hostile panic destructors remain trusted. The
broadcast tests exercise failed callbacks and hostile secondary
payloads under Miri. Both executor suites exercise the same loop.

The event client now applies the shared visit proof to its own detached
batch. The callback result at each index satisfies the callback contract
for the observer from that exact ticket. An induction over the outcome
log identifies the earliest unguarded failure or proves none occurred.
Replacing it with the most recent failure failed the induction.

### Overlapping observer operations

[The AtomicWaker history](../crates/verus-async/temporal/observer_history.rs)
assigns each registration a fresh logical index. Replacement, explicit
take, wake and final retirement use the shared slot transitions. The
returned observer and its affine acknowledgement survive later slot
changes independently. A callback can install a new observer and
finish after another detached callback without changing the latest
registration. Forgetting to retire the acknowledgement failed the
temporal finish relation. Registration order is ghost state, with no
counter or allocation in the implementation.

### One-shot endpoint and callback ownership

[The session invariant](../crates/verus-async/temporal/oneshot_session.rs)
combines the publication log in verus-memory with the registration
handshake. It checks the production slot bodies on arbitrary payloads
and observers. A pending poll retains its endpoint right. A terminal
poll, a drop and a send each spend the corresponding right. Publication
can detach a separate observer right that survives receiver retirement.
After both endpoints and that right retire, every commit has exactly
one take or discard and neither runtime field holds a resource.
Removing receiver retirement from cancellation failed the invariant.

A receiver can own a reply when it is dropped during an unrelated
panic. The receiver detaches the slot before running its destructor.
`discard_reply` follows the receiver token through that transition
and hands the exact stored value to a single checked visit. Its callback
receipt records whether unwinding had already started. An ordinary
drop propagates the destructor failure. During unwind the secondary
failure goes to the disposal callback and the original panic survives.
The panic flag, catch boundary and actual destructor behavior are
external. A subprocess regression covers both cases, with an in-process
variant under Miri.

Callback failure consumes the right without proving a notification.
The liveness argument still requires service of outstanding wakes.
The mapping of the Rust endpoint Options to ghost rights, locking,
Arc lifetime and external callback execution remain trusted.

The reentrant delivery proof and public API test replace a registration,
publish or abandon, then synchronously poll or drop the receiver inside
the callback. The callback may return or panic after receiver retirement.
All eight cases preserve payload ownership and retire the last observer.
The runtime test also checks reference counts under strict-provenance Miri.

The one-shot temporal client projects each operation to its observable
unlock or callback completion. After resolution, fair callback completion
and fair receiver service lead to either complete retirement or a failed
wake with a live receiver. A receiver may also retire before the callback
returns. In that case terminal cleanup still waits for the callback.
An extra assumption that a failed wake receives independent polling or
cancellation suffices to prove retirement after resolution
under these service assumptions.

### Exclusive endpoint calls

[The exclusive call proof](../crates/ritsu/proofs/exclusive_endpoint.rs)
moves the sole member right into the pending SPSC send or SPSC/MPSC
receive. Each FIFO retry keeps the same live identity while pending.
Completion and explicit withdrawal empty the registry for that
direction and return membership. A second member right for the same
single endpoint contradicts the atomic count and member map. The
opposite direction can still make progress during the borrow.

This projection assumes ordinary Rust borrow and destructor behavior.
It releases the ghost right at the terminal cut, which is the earliest
a caller may drop the completed future. It does not establish cleanup
or progress if a caller forgets a future, leaks its allocation or holds
an unpolled future indefinitely.

The two-sided withdrawal proof starts with a selected receive and an
outstanding offer. Cancelling the offer and dropping the sender preserve
the FIFO. Withdrawing the selected receive then permits a fresh receive
to take precisely the oldest value. Final receiver release returns the
entire remaining suffix for destruction and settles both registries.
The matching SPSC test checks payload identity and reference counts on
both sides of each terminal cut, including under Miri.

### Progress without competing callers

[The exclusive progress client](../crates/verus-async/temporal/exclusive_progress.rs)
uses the sole live call to show that a physically queued ticket cannot
coexist with readiness on that side. The shared FIFO transitions prove
that an opposing call, closure, or cancellation preserves readiness once
established. A subsequent poll consumes the call or reports closure
even at ticket exhaustion. Nonterminal stages have zero predecessors
and zero losses to competing calls. Permitting a ready poll to stutter
failed the temporal proof.

For SPSC in either direction and the MPSC receiver, conditional progress
requires a peer or closure to establish readiness, then fair polling.
The finite barging premise remains for MPSC producers and both MPMC
directions. These results assume that the target is retained, callbacks
and scheduling provide the required polls, and no outstanding call
is leaked. The proof starts at the queue cut after budget admission.

### Deferred blocking notifications

[Signal rights](../crates/verus-async/temporal/signal_rights.rs) attach
one affine receipt to a committed FIFO send when a blocking receiver
is enrolled. Only the first close issues a broadcast receipt. Both
types of notification can run after intervening payload operations.
Completing one receipt preserves the other outstanding notifications.
The close operation projects directly to the existing shutdown service
theorem. The new Loom race delays notify_one until after notify_all,
an intervening receive and retirement of the last sleeper. Neither
receipt confers ownership of the message.

Each blocking enrollment now owns an affine identity until its thread
resumes. A recheck consumes that identity before choosing another
enrollment, a single read or a batch swap. The ready paths use the
same FIFO permissions as the asynchronous operations and project to
terminal service after closure. Keeping a stale identity across
resumption failed the registry equality. The Condvar and its choice
of thread remain trusted. Ready counts do not identify a particular
scheduled thread and give no per-thread starvation bound.

An executable witness combines these cuts from channel creation through
shutdown. A sleeper enrolls before a send. Another receiver may take the
payload before close. The broadcast lets the original thread finish a
batch read, then the first sender finally notifies the empty wait set.
All signal and enrollment receipts settle, and the value appears exactly
once across the competing single receive and the returned batch.

### Parker across multiple waits

[The cycle invariant](../crates/verus-async/temporal/park_cycles.rs)
maintains one atomic permission across parks, a count of unmerged
publications and consumptions, and one affine notification receipt per
publish that observed WAITING. A stale notification can make a new
waiter recheck, but it cannot consume a token or discharge a newer
notification. A mutation clearing the current debt on any notification
failed the invariant. All generations are ghost state.

The runtime separates the release swap from the locked notification
so Loom can delay the latter across two claims. The temporal witness
covers stale notification before and after a new release, including a
coalesced repeat. The atomic permission proof uses SC cuts. The separate
iRC11 visibility proof, Condvar semantics and callback scheduling
remain distinct parts of the argument.

The four [production atomic expressions](../crates/ritsu/src/primitives/park_atomic.rs)
are now shared with the temporal permission client. Its checked word
requires an Acquire claim, waiting load and final swap and a Release
advertisement. CI weakens each expression independently and checks
that the corresponding operation violates its precondition. Another
control rejects using an old receipt to clear the current debt.
These checks detect ordering drift without asserting that every
weaker instruction admits a counterexample on hardware.

[The weak-memory client](../crates/verus-memory/irc11/park.rs) now
extracts the same operands and orders into PAtomicWeakU8 operations.
Each successful RMW extends a dense modification history. The physical
release appends the publishing view, and both the fast claim and the
final swap acquire every view in a coalesced release sequence.
The load proof allows a stale WAITING read until the consumer's view
passes registration. The sleeping mutex and Condvar must supply the
eventual recheck. Weakening the acquisition still fails visibility.

[The weak round](../crates/verus-memory/irc11/park_round.rs) starts
with the physical claim from IDLE and maintains the registration
timestamp across repeated release swaps. Given the sleeping mutex
transfer of the first notifier's view, the subsequent Acquire load
cannot read the older WAITING state. Removing that transfer failed
the no-resleep postcondition. A racing timeout consumes all releases
already present or restores IDLE for a later publisher. The standard
mutex's transfer of the view remains a premise.

The [lock history client](../crates/verus-memory/irc11/park_lock.rs)
derives that view transfer from a chain of ordinary unlock-to-lock
edges on one mutex. After a terminal swap and a second claim, a
notification from the first registration may contribute its view
without creating a new token. The executable recheck then observes
WAITING in the absence of a second publication. The shared
[transfer lemma](../crates/verus-memory/proofs/support/mutex_transfer.rs)
does not verify the implementation of the standard mutex or Condvar.

### Writer admission through reader retirement

[Writer gate cuts](../crates/verus-async/temporal/writer_gate.rs) use
the capacity-one holder registry inside the same turnstile as the
reader permissions. Enqueuing a writer establishes its exact FIFO rank.
Returning a reader's short permit or a writer's cleanup permit advances
every queued target, and selection detaches the matching wake while
preserving the future. Accepting that selected ticket establishes the
precondition for the first drain probe. The snapshot and physical
reader reports remain live across that handoff.

Refreshing a queued writer now preserves all ranks and replaces exactly
its own wake record. Cancelling a queued turn retires that observer.
Cancelling a selected turn forwards the free permit to the oldest peer.
The cancellation proof tracks all surviving writer ranks and the
observer selected at each handoff.

The composed witness starts with a reader holding the gate. Two
writers queue, the second refreshes its observer and the selected
head cancels. The successor takes the turn but cannot take the value
until both reader release and delayed reporting finish. The proof
then replaces the payload, returns the gate and extracts the new value.
Keeping the stale gate observer failed the forwarding assertion.
A public API regression reenters try_read and try_write from both
wake callbacks and checks that neither can bypass the writer.

A second witness holds the final reader's detached observer through
cancellation of its target and a full successor write. The observer
permission survives until after extraction of the new payload. A Miri
regression uses a real Wake callback to cancel the drain and poll
the successor synchronously before returning.

[The input-based progress theorem](../crates/verus-async/temporal/writer_inputs.rs)
labels the gate release or selected withdrawal, target poll, admission
probe, reader release and report, and final writer poll. It requires
weak fairness of the relevant operation for each stage, without asking
the scheduler to predict a lower rank. Each relevant cut of a live
target proves that decrease. Counting unrelated actions as service
failed verification. The theorem excludes cancellation or unwinding
of the target and still requires timely release by preceding owners.

### Guard and direct payload access

Mutex and RwLock use shared bodies for viewing an occupied slot,
editing its value and consuming the slot. The mutable reference
contract tracks the final value through the end of the borrow.
Mutex permissions follow a guard update, release, get_mut update and
into_inner. The reader proof follows a snapshot through the separate
Arc release and report, then permits direct mutation and extraction.
Miri checks the identity and last reference of non-Copy payloads.
Arc uniqueness checks, the absence of escaped weak handles and the
Rust borrow discipline remain trusted. The direct access results
assume that a guard has not been forgotten.

### Owned guard transfers and a reentrant writer refresh

The [checked transfer](../crates/ritsu/src/sync/guard_steps.rs) moves
both the permit and the value out of a borrowed writer. The mutex and
reader reuse the checked single-slot withdrawal. These operations leave
empty fields before the wrapper skips its borrowed destructor.
The [mutex trace](../crates/ritsu/proofs/mutex.rs) converts both the
releasing owner and the successor after a cancelled handoff.
The [turnstile proof](../crates/ritsu/proofs/turnstile.rs) admits writer
conversion while the gate has queued calls. Conversion preserves the
whole gate state. The owned writer restores the payload before returning
its credit.

A [separate race](../crates/ritsu/proofs/drain.rs) checks each position
of the final reader report relative to writer cancellation and successor
registration. The turnstile proof also checks the case where replacing
an observer releases the last reader and then unwinds. The reader takes
the new notification. Cleanup finds an empty observer slot and returns
the gate to a queued writer, which can acquire and restore the original
payload. The [runtime test](../crates/ritsu/tests/drain.rs) runs the
failing destructor and checks both wake counts and last-reference cleanup.
Callback behavior, stack unwinding, the wrapper's field drop order,
standard Arc and the mapping from synchronized calls to proof steps remain
assumptions.

### Cancellation with two pending notifications

A condition waiter selected by notify_one keeps the notification while
reacquiring the mutex. A single drop may need to pass on both a reserved
mutex turn and that separate notification, even when both queues assigned
the same numeric ticket. The [combined cancellation proof](../crates/ritsu/proofs/initialization.rs)
uses the mutex state at withdrawal and the condition state at its later
withdrawal. It checks removal of both rights and selection of each queue's
oldest remaining observer. A callback between them can change the condition
queue. The theorem requires that the single notification still belongs
to this waiter, which a broadcast alone cannot revoke.

[Loom](../crates/ritsu/loom/tests/initialization.rs) races mutex release
and late enrollment with cancellation. The [runtime test](../crates/ritsu/tests/initialization.rs)
uses a panicking mutex callback while the condition recipient is still
waiting. Rust unwind cleanup and actual callback execution are tested
assumptions. The proof checks the transfers themselves.

On successful reacquisition the selected ticket claims the exact mutex
payload before the condition right is disarmed. The waiter removes only
its own single notification. A broadcast recipient returns the same
payload without removing a different waiter's selection. The successful
cut checks this for any current notification map, including a later
broadcast. Loom races completion against another selection. The runtime
test checks the late waiter remains blocked through guard release and
observes the updated value after its own notification.

### Reentrant observer retirement

A mutex waiter refresh can drop an old observer that owns the selected
predecessor. Cancelling that predecessor transfers the reservation to
the refreshing waiter before retirement unwinds. The lock_handles proof
follows these two cancellations through the common poll and cancellation
bodies, identifies both forwarded observers and recovers the original
payload through the last guard. The native regression triggers the
nested cancellation from a real destructor and checks tail service
under Miri. Rust unwinding and the external callback remain trusted.

### Conditional writer admission

RwLock try_write holds the gate while probing the payload, using the
same gate-to-data order as try_read. A live reader or an outstanding
departure report leaves both the payload and the free turn unchanged.
Only successful probes debit a turn and clone the permit owner. No
callback or user code runs in this section. The reader ledger verifies
the shared claim_turn branch, including preservation of the whole
state on failure and uniqueness of the successful writer. Loom races
the probe with the physical release and its separate departure report.

The sync benchmark includes blocked and successful try_write calls.
On one pinned CPU, alternating release binaries over four invocations
per build and discarding round zero gave these medians over 28 batches
of 100,000 calls each, in ns per operation.

| Operation | Before | Conditional | async-lock with conditional run |
| --- | ---: | ---: | ---: |
| Blocked by one reader | 19.51 | 8.92 | 13.86 |
| Acquire, update, release | 32.32 | 26.14 | 22.65 |

An earlier set of 28 batches measured the blocked path at 20.46 and
8.98 ns. The successful baseline was noisy at 73.47 ns in that set.
These are immediate calls on a shared build host. The measurements
do not establish queued throughput or the cost of reader handoff.

### Writer handoff after two readers

The [writer mode](../perf/src/bin/mutex_handoff.rs) times two reader
acquisitions, a pending writer, the first reader's release, a second poll
with a different waker, the final release, and exclusive increment and
release. The cancellation case first drops a pending writer with both
readers still active. Direct polling excludes scheduler and parking
latency. Each batch checks the final payload and notification count.

[Raw batches](../perf/writer-handoff.csv) from [the pinned run](https://github.com/mkusaka/ritsu/actions/runs/52089714471/job/161065372940)
used logical CPU 0 of a four-vCPU AMD EPYC 9V74 Linux runner, x86_64,
stable Rust 1.100.1. Run `cargo build --release --locked --manifest-path perf/Cargo.toml --bin mutex_handoff`
then `taskset -c 0 perf/target/release/mutex_handoff --writer`.
Each column is the median of eight rotating rounds after warmup, with
100,000 handoffs per round. Mean includes the sampling loop. Percentiles
time individual operations. Allocation and wake counts are per handoff.

| Case | Engine | Mean ns | p50 ns | p99 ns | Allocations | Bytes | Current wakes | Prior wakes |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Refresh | ritsu | 155.8 | 120.0 | 150.0 | 0.000 | 0.000 | 1.000 | 0.000 |
| Refresh | tokio | 138.8 | 100.0 | 151.0 | 0.000 | 0.000 | 1.000 | 0.000 |
| Refresh | async-lock | 170.7 | 140.0 | 160.0 | 1.000 | 56.002 | 1.000 | 0.000 |
| Cancel then refresh | ritsu | 186.5 | 150.0 | 190.0 | 0.000 | 0.000 | 1.000 | 0.000 |
| Cancel then refresh | tokio | 174.1 | 140.0 | 190.0 | 0.000 | 0.000 | 1.000 | 0.000 |
| Cancel then refresh | async-lock | 237.0 | 201.0 | 221.0 | 2.000 | 112.002 | 1.000 | 0.000 |

The native path allocated nothing in either case. The single-host mean
was about 12% above Tokio for refresh and 7% above it with cancellation.
The median round p99 differed by at most 1 ns between the two, below
the useful resolution for drawing a tail-latency conclusion.
One candidate for a paired comparison is the extra data lock on final
writer admission. Do not trade away the ownership order around observer
retirement to remove it.

### Combined drain reservation experiment

Keep the current writer path. Candidate B removed the final data mutex
reacquisition. It reserved the value and permit together at the end of
a drain poll and installed the guard before retiring the unused observer.
The added transfer changed the mean by less than one percent in opposite
directions. A faster refresh did not justify the repeatable slowdown with
cancellation or the extra cleanup path.

[Raw paired batches](../perf/writer-paired.csv) compare baseline A
`130e6d98` with candidate B `a9f4dd66`. [ABBA](https://github.com/mkusaka/ritsu/actions/runs/52090182896/job/161066890083)
ran on AMD EPYC 9V45 and [BAAB](https://github.com/mkusaka/ritsu/actions/runs/52090182896/job/161066890288)
on Intel Xeon Platinum 8370C. Both Linux jobs used Rust 1.100.1, release
builds and logical CPU 0. The two hosts differ substantially in absolute
time. Each used the rotating writer driver above. Drop round zero of each
process and pair adjacent A and B processes on the same host by round and
cancellation mode. There are 16 pairs per row. Time columns are medians
of per-round means or p99 values in ns per handoff. Changes are median
matched percentages, so they can differ from ratios of column medians.

| Mode | Order | Mean A | Mean B | Change | p99 A | p99 B | B faster |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Refresh | ABBA | 284.43 | 283.63 | -0.39% | 265.50 | 261.00 | 12/16 |
| Refresh | BAAB | 359.86 | 357.70 | -0.63% | 350.00 | 345.00 | 12/16 |
| Cancel then refresh | ABBA | 361.81 | 366.58 | 0.89% | 341.00 | 341.00 | 3/16 |
| Cancel then refresh | BAAB | 467.00 | 469.88 | 0.63% | 457.00 | 456.00 | 2/16 |

Neither native version allocated in the measured loops. Every engine
delivered one wake to the latest observer and none to the old one.
These timings cover direct polling of a reader handoff, with no waiting
for another thread or scheduling by an executor.

### Probe before preparing a writer observer

The writer now checks for exclusive access before cloning the waker.
A ready poll withdraws the payload and permit immediately. If the same
observer is still registered, the poll keeps it. A changed observer
requires unlocking, cloning, then checking the reader count again.
The [drain proof](../crates/ritsu/proofs/drain.rs) covers arbitrary
reader reports during the unlocked interval. [Loom](../crates/ritsu/loom/tests/drain.rs)
races the last report with the probe and the recheck. The positive
identity comparison depends on the standard waker contract.

The [source guard](../scripts/observer-cuts.py) pins the two unlocks
before cloning and retirement, the final recheck, permit extraction,
cancellation, reader departure and payload restoration. It checks the
order of the owned guard fields because dropping the last lock reference
can run a user destructor. It compares the reviewed bodies and cannot
prove the standard mutex, field-drop semantics or compiler lowering.

[Raw paired batches](../perf/writer-probe.csv) compare baseline A
`2b8f21b6` with candidate B `f3d109c3`, independently of the previous
experiment. [ABBA](https://github.com/mkusaka/ritsu/actions/runs/52090733149/job/161068667119)
and [BAAB](https://github.com/mkusaka/ritsu/actions/runs/52090733149/job/161068667443)
both ran on Xeon 6975P-C Linux runners with Rust 1.100.1, logical CPU 0.
The pairing and units are the same as above. Across both orders,
median paired mean time fell by 4.91% for refresh and 3.43% with
cancellation. Median paired p99 fell by 9.41% and 6.65% respectively.
Neither native binary allocated in the measured loops. The new path
won all 64 native comparisons. Tokio remained faster at 223 ns and
283 ns per handoff in the candidate runs. These direct-poll batches
do not predict cross-thread latency.

| Mode | Order | Mean A | Mean B | Change | p99 A | p99 B | B faster |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Refresh | ABBA | 298.33 | 282.13 | -5.43% | 287.00 | 259.00 | 16/16 |
| Refresh | BAAB | 297.33 | 283.73 | -4.50% | 287.00 | 260.00 | 16/16 |
| Cancel then refresh | ABBA | 380.82 | 365.79 | -3.89% | 370.50 | 344.00 | 16/16 |
| Cancel then refresh | BAAB | 379.56 | 367.42 | -3.26% | 369.00 | 346.00 | 16/16 |

### Reader prefixes and detached grants

The semaphore balance invariant now orders all live grants, including
ones still awaiting a callback. Every selected ticket is older than
every queued ticket, even with multiple permits. This is a statement
about selection order. Recipients may finish in a different order.
Reversing the inequality failed verification on enrollment and release.

For an arbitrary selected reader and a queued writer, the turnstile
proof follows either cancellation or successful admission. Each path
selects a successor no later than the writer, decreases the writer's
gate rank and preserves the queue suffix. Only successful admission
creates a reader obligation. The native and Miri regression checks
all eight cancellation subsets among three successive readers, then
requires the later reader to see the writer's update. Dispatch is
still serial, one granted turn at a time.

### Concurrent rollback and new signals

Notify and AutoResetEvent now share the semaphore's selected-prefix
invariant. The signal ledger considers both orders of a new publication
and rollback of an uncommitted delivery. Given at least two queued
waiters it proves that the oldest two receive distinct grants with
their original observers, there is no merge, and the rest of the queue
is unchanged. Loom also lets the later recipient run first, then
cancels the earlier recipient and checks forwarding to the suffix.

### Required callbacks for grants

The mutex, semaphore, notification and buffer inventory queues now
store Waker directly. The type for early enrollment still accepts
an empty slot. This matches the observer type in the grant proofs
and removes the optional callback filter at selection. Both queues
use the same BTreeMap and ticket counter.

The buffer loan proof now composes clearing, credit return, cancellation
of the selected request, the next grant and checkout with an arbitrary
remaining suffix. It preserves both notices and the unused observer.
This path needs no new ticket, even at the counter limit. Loom covers
the final three ticket values and the native Miri regression checks
the refreshed callback, zeroed buffer and allocation address. Verus
tracks contents and ownership, leaving allocator identity to Rust.

Channels, Barrier, CountdownLatch, WaitGroup and CancellationToken also
require a callback for every physical ticket. The channel
[permission map](../crates/verus-async/temporal/registered_observers.rs)
has exactly the same domain as its physical queue. Closing a channel
moves both maps to the dispatcher. Each iteration consumes one
permission and returns one observer. Condvar still enrolls before
unlocking the associated mutex and can receive a notification before
its first observer is installed. It retains the optional callback type.

### Mutex observer permissions

The mutex now uses the channel's registered observer proof for poll,
unlock and withdrawal. Each queue key has one permission for a callback
value. Refresh returns its exact predecessor. Unlock and selected
cancellation consume one permission when a successor exists, return
the corresponding observer and establish the service step for every
waiting ticket. An ordinary withdrawal consumes only its own observer.
The physical replay carries observer rights and the protected payload
permission through the same operations. The `withdraw_target` cut also
checks what happens when interest ends. Withdrawing a queued waiter
returns its own observer. Withdrawing a selected one leaves any earlier
detached callback outstanding. In the same step it reserves the payload
for the oldest successor and returns that successor's callback, or clears
the reservation when nobody remains. Neither case creates a guard or
changes payload ownership. The `interruptible_service` theorem permits this
withdrawal at any point after enrollment under the same role fairness
as uninterrupted service. Cancellation strictly reduces the work left
even when the dispatcher still holds a receipt. In this theorem a settled
ticket may have acquired or withdrawn. The `after_withdrawal` theorem
separately checks that the old callback obligation eventually clears
and stays cleared, assuming
only fair service of the callback. Later guard owners need not release
for this result. The actual Waker vtable and executor repoll remain trusted.

[Source checks](../scripts/fair-queue.py) compare the Rust mutex and
permit adapters with the order assumed at these boundaries. They check
reservation tests, budget rechecks after cloning, rollback on failed
delivery, unlock before callback and the direction of observer transfer.
They catch source drift. They assume the locking and Waker contracts
and do not establish semantic equivalence of Rust and Verus.

### Grant callback ownership

The [registered credit projection](../crates/verus-async/temporal/registered_credit.rs)
instantiates the observer transfer proof for Semaphore, Notify and
AutoResetEvent. Enqueue, refresh and selected repoll now carry the
callback permissions alongside the future or staged delivery. A
returned charge, publication, failed delivery or selected cancellation
removes exactly one observer whenever the pending map is nonempty.
Each removal establishes the same service step for every remaining
target. Ordinary cancellation returns the removed observer without
sending a notice. Swapping these two outputs failed the cancellation
contract. External callback execution is still an assumption.

### Pool inventory with live loans

The [inventory client](../crates/verus-async/temporal/inventory.rs)
starts from a nonempty cache of initialized zeroed buffers. Its
authoritative charge table and actual cached vectors sum to capacity.
Each checkout, including a repoll after selection, returns the vector
with an affine permit for this pool. Both cancellation and credit
return account for registered observers. A selected cancellation moves
a grant without moving a vector. Clearing takes place outside the
inventory lock while the charge remains live.

The direct access proof uses the same suffix and padding contracts as
the native completion model. A concrete write to any exposed byte,
clear, return and second checkout yields zero there. Disabling the
clear failed the ownership-preserving scrub contract. Once the live
and charged tables are empty the cache has every credit, only clean
entries and no outstanding callbacks in the queue. This assumes a
correct initial allocator and locking. It does not prove eventual
return of forgotten leases or backend completion.

### Ordering at acquisition

Mutex and the single-turn RwLock gate grant a guard only to the
oldest live ticket. An immediate mutex acquisition requires no live
ticket. The semaphore proves a different bound at successful claim.
The number of earlier live tickets plus the number of already held
credits is strictly below capacity. This includes unobserved grants.
It implies strict ticket order at capacity one.

The claim does not bound how many later operations can finish before
a delayed recipient. A two-permit proof and native test let the second
recipient finish while the first retains its reservation. The test
cycles the other permit 128 times and then recovers both credits.
Forcing strict completion order at every capacity failed verification.

### Notification during unwind

AtomicWaker replacement and wake, WaitQueue wake_one and Condvar
notify_one now use the same unwind guard as guard release. A callback
or retired observer destructor can panic during an existing unwind.
The native regression and Miri preserve the outer failure through
all four callbacks, then consume the selected listeners. An ordinary
wake still propagates its callback panic. Arbitrary Waker cloning,
external panic hooks and aborting panics remain outside this guard.

The inline listener invariant shares the selected-prefix law with
the semaphore and mutex. A detached-batch proof starts dispatch,
reuses the empty inline slot, cancels one detached listener and
repolls another. The second detached observer remains owned by its
batch and the fresh subscription retains its own observer.

The single-callback dispatcher now shares its branch with the
AtomicWaker receipt proof. The proof routes the detached observer and
wake mode to the isolated adapter on unwind, and to the ordinary
adapter otherwise. After callback resolution the receipt is retired.
Reversing that branch fails a CI control. The model represents callback
failure by a result and assumes the isolated adapter contains it.
Rust unwinding and the underlying catch operation remain trusted.

The waiters comparison used one pinned CPU and alternating release
builds over four invocations each, dropping round zero. Median ns per
operation across 48 batches of 50,000 calls each were 15.69 before
guarding and 15.70 after for register plus wake, with atomic-waker at
16.33 in the guarded runs. Queue-one took 48.15 before and 48.67 after,
with event-listener at 72.16. Both native cases remained allocation
free. These small differences are within normal shared-host variation.

### Mutex handoff with an outstanding notification

The permit suite's `mutex_history.rs` follows a persistent ticket through
the live observer map, selection, guard acquisition and callback retirement.
It uses the lock and ticket bodies checked by `lock_handles.rs`, the
registered observer permissions and the single-callback dispatcher. Either
the callback or a repoll can finish first. The executable witness starts
from a new mutex, acquires it, enrolls a waiter, replaces its observer,
unlocks, processes both orders and recovers the protected payload. The
native test holds the replacement callback open during acquisition.

On an arbitrary history of projected steps, the count of earlier entries
plus selection, guard and callback obligations never grows. Weak fairness
requires unlock or cancellation of an already selected peer while queued,
settlement of a detached callback and a repoll when selected. Treating an
ordinary queued repoll as service fails the decrease proof. The theorem
does not assume that the rank decreases. It does assume these operations
happen, so a forgotten guard, an unscheduled task or a blocked callback
can prevent progress. A delivered guard means the poll has staged ownership.
If selection races observer cloning, returning it to the user requires
normal disposal of that unused observer.
Serialization, Waker adapters, Rust cleanup, and the embedding of all
library calls into the projected histories remain obligations.

### Mutex repoll without replacing the same observer

Before cloning, a registered waiter probes the ticket map. A selected
ticket consumes its reservation and moves out the payload. A queued
ticket borrows its exact prior observer. On a positive `will_wake` match
the poll can return pending immediately. Otherwise it unlocks, clones and
rechecks through the original poll body. This adds a second lock operation
when the observer changes. The shared probe and the handoff witness check
the ownership transfer with no borrowed callback escaping the lock.
Waker equivalence relies on the standard library. Loom exercises selection
before the probe, between the probe and the refresh, and after refresh.

Run `cargo run --release --locked --manifest-path perf/Cargo.toml --bin mutex_handoff`.
The driver polls one waiter while a guard is held, releases the guard and
requires immediate acquisition, a single wake of the final observer and
a protected counter increase. The table reports median wall ns per handoff
on one pinned CPU over four alternating runs per build, each with eight
100,000-operation samples after warmup. The comparison engines were
measured in the updated runs. CPU columns use 12 alternating invocations
per version with `--native-only` and `RITSU_MUTEX_CASE` set to each named
case, counting process user plus system time across all nine rounds.

| Case | Previous | Current | Tokio | async-lock | Previous CPU | Current CPU |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| plain | 53.67 | 53.35 | 52.56 | 106.08 | 60.92 | 57.19 |
| once | 63.04 | 60.08 | 61.33 | 123.00 | 65.23 | 62.23 |
| repeat (four) | 89.74 | 76.53 | 89.80 | 170.93 | 95.39 | 78.52 |
| replace | 62.98 | 67.06 | 67.20 | 131.11 | 65.18 | 67.41 |

The material gain is on repeated polls with the same observer. Changing
observers costs more. The plain wall difference is within measurement
noise. The first native entry allocates a tree node, reused thereafter.
These samples exclude OS scheduling between peers and do not estimate
cross-thread throughput.

### From mutex enrollment to permanent ticket retirement

The permit proof now replays checked operations over the protected slot,
live ticket authority, queued observer permissions, an outstanding callback
and the actual guard transfer. The enrolled state comes from a pending poll.
Release, peer and target polls, an unchanged-observer probe, cancellation,
failed try-lock and callback settlement supply operation postconditions.
The proof derives the map projection, including callback identity. The
target's live right can disappear only in an observation returning the
first permitted guard with the protected payload. It cannot reappear.

The temporal theorem starts at enrollment without a supplied queue bound.
A reserved predecessor can cancel or acquire. After acquisition the next
service is a guard release. The proof also requires detached notification
settlement and subsequent polling if a target has not already acquired.
A queued target refresh cannot stand in for the predecessor. Every such
history eventually keeps the ticket retired and its callback settled.
This is conditional on persistent target interest and operation service.
The external scheduler, mapping of Rust lock scopes to replay frames and
ordinary return or contained failure of callback adapters remain premises.

The temporal proof now separates four service duties. A guard owner
releases, the selected predecessor identified by ticket polls or cancels,
the detached callback settles and the recipient polls. Each duty needs
weak fairness only while it remains current. Unrelated operations preserve
the current duty, including the identity of a selected predecessor. The
shared `role_progress.rs` lemma turns independently fair actions and a
non-increasing measure into a one-step reduction. It also checks that the
responsible action stays enabled. This does not guarantee that user code
will release a held guard or that an external executor will schedule it.

### Withdrawing a credit request during notification

A target can disappear after its callback has been removed from the
queue. The semaphore then transfers that credit to the next observer
or restores one free unit. A signal can also merge with an already
stored signal. The registered cancellation proofs check these counts
alongside the exact observer map and the live registration authority.

The `withdrawal_frame` projection records withdrawal without exposing
a charge. A callback already detached for the cancelled waiter has its
own outstanding obligation, even if a successor was notified during
withdrawal. For a legal continuation, `withdrawal_settles` requires fair
service only for this callback. It does not assume another permit return
or signal publication. The `interruptible_credit` theorem admits withdrawal
at any waiting step in the full history under the original role fairness.
The rank drops on withdrawal even when a callback remains outstanding.
Once a charge is staged, only its normal delivery or rollback can settle it.

### Credit delivery with detached notifications

The semaphore and auto-reset signal proofs now carry the ticket's actual
observer permission, a staged charge or outcome, and any detached callback
in the same history. Selection preserves every surviving observer. A repoll
can stage the charge before notification finishes. Under separate fairness
for offers, callback settlement, polling and disposal, the target eventually
finishes with no staged charge or outstanding notification. Completion can
mean rollback of a failed delivery. Repeated unrelated operations cannot
settle an outstanding callback. The proof assumes a persistent waiter and
a history of the checked operation effects.

Two executable witnesses use the registered queue bodies and callback
dispatcher. A semaphore returns the sole credit on either commit followed
by permit drop or disposal failure, even if the callback fails later.
A second signal issued during disposal remains stored after success and
coalesces with the returned credit on rollback. Rust tests hold a refreshed
callback open on another thread while acquiring and releasing the permit
or merging later signals. Standard-library lock serialization, scheduler
service and external callback behavior are still trusted.

A borrowing proof for each acquisition API keeps a target waiter right
live while another client enrolls, refreshes or claims. Disjoint rights
also justify removing a peer or forwarding its selected grant. The
forwarding witness detaches a first notification, replaces the second
waiter's observer, cancels the first waiter and consumes the forwarded
signal. It recovers the original detached callback, the retired observer,
the refreshed callback and the unused poll observer separately. A native
test performs this replacement and cancellation from the first callback
itself and checks that the stale observer never runs.

### RwLock service after gate admission

**Proof scope.** Verus and verus-tla can establish conditional progress
from admission to exclusive reservation over the existing reader ledger.
The proof can distinguish physical release, delayed reporting, callback
settlement, drain polling and reservation after a successful poll. A reader
or a callback that never returns is outside this claim. The implementation
of standard Arc, the external scheduler and the mapping of mutex scopes
to individual replay frames remain assumptions.

The [writer history](../crates/verus-async/temporal/writer_physical.rs)
now checks each of those steps after a selected writer takes the gate.
It counts live references, delayed reports, the observer already taken
by the final reader and the writer's own remaining actions. Independently
fair service of each outstanding role suffices. A different reader's
departure may change the responsible reader only when the work decreases.
Queuing, cancellation or a failed try-lock at the gate cannot discharge
another reader's obligation.

For an acquisition that stays interested, the history eventually records
exclusive access and a settled callback. The recorded reservation is a
snapshot of that acquisition. Later uses of the lock are outside the
history. A checked execution keeps the detached observer live while the
writer repolls. A final report before the probe permits immediate
reservation. A report between probe and recheck leaves the unused clone
with the polling task. Separate pointer permissions account for the
retired clone and the selected callback while a reader tries to enter
the held gate. Callback completion remains a scheduling assumption.

The [turnstile proof](../crates/ritsu/proofs/turnstile.rs) also checks
an unwind during observer retirement in both orders. The final reader
releases its physical reference before reporting. The departing writer
keeps its permit until cleanup and the selected successor receives the
original payload. The proof models the callback outcome as an input.
Negative controls reject skipping either reservation, omitting the
detached callback from the work count and crediting unrelated service.

### Connecting a queued writer to physical reader service

**Proof scope.** The capacity-one holder balance exposes the oldest
selected ticket when no owner holds the gate. This makes conditional
progress over actual gate operations and reader steps feasible. A later
arrival can never become the current service role while an earlier
writer stays live. There is no guarantee for a writer that withdraws,
forgets a guard or stops being polled. Scheduling a selected gate
ticket includes delivery or independent rechecking of its wake.

The checked session now starts with a successful writer enrollment. Its
rank counts every live request through that writer, including a selected
call whose wake record has already left the queue. The extra owner bit
distinguishes accepting a turn from releasing it. Whenever the owner is
absent the balance equation identifies a unique selected recipient.
New arrivals, including those in the selection gap, cannot increase the
rank. Checked release, cancellation, claim, refresh and enqueue operations
project to the session with the actual ticket and notification maps.

After the target accepts its turn, the rank switches to the bounded
physical reader work above. One temporal proof reaches a recorded
reservation with all reports and the detached notification settled. It
assumes fair service by each current holder, selected recipient and
reader or writer role, available counters, and continued interest by
the target. A holder's internal work before release is covered by that
release assumption. The proof leaves executor scheduling and the standard
library lock and Arc implementations trusted. Two controls reject treating
any operation as a release and omitting a peer cancellation.

### Listener service including detached callbacks

**Proof scope.** The listener service proof can track the exact identities
of callbacks across a detach, including a listener repolled before
its own callback. The existing permission map and ordered visit loop
support an exact partition of visited and outstanding observers.
This permits conditional progress from the physical ticket through
both dispatch and repoll. It assumes the callback returns or reports a
caught failure, the registering task remains interested and receives
another poll, and publication continues while the ticket is queued.

The visit sequence now has exactly the detached permission domain.
For any registered callback, the checked loop returns a unique index
whose outcome satisfies that callback's contract. Listener keys without
registered observers have no callback. The representation of consuming
iteration by ordered extraction and the Rust callback adapter remain
trusted.

One temporal argument covers the FIFO prefix, selection or broadcast,
the associated callback work and the target's final poll. Its rank
reserves room for one inline key and the maximum tree length before
selection. New subscribers and later broadcasts cannot add work to the
detached batch. The checked operations allow a repoll before a callback
returns, including a failed callback. Completion needs both consumption
of the ticket and settlement of the tracked dispatch. A callback that
does not schedule a poll requires independent repolling. Controls
reject an unrelated operation counted as a callback return and loss
of an in-flight callback while visiting a slot.

### Progress with overlapping AtomicWaker receipts

**Proof scope.** The registration log and per-generation receipts
support a temporal theorem over arbitrary sequences of checked slot
operations. An empty wake cannot service a future registration.
Replacement, take and wake must distinguish the mode of the displaced
generation. The proof can assume fair input at an occupied slot and
separate fair resolution for each detached receipt. It cannot require
Rust callback code to terminate or a returned handle to be used.

The checked history now appends a fresh generation on every registration
and preserves every earlier value across slot updates. A callback
acknowledgement is legal only while that generation owns an outstanding
receipt. The public take path transfers the original value and settles
the receipt at transfer. The checked callback adapter settles it after
ordinary or isolated dispatch. A single temporal argument over these
histories covers any chosen generation, including arbitrarily many
later re-registrations and out-of-order completions. If the occupied
generation can only be displaced by a wake, its settled mode must
be wake. Otherwise retirement is also possible. A negative control
rejects counting an unrelated callback as service.

The register and wake client checks a pair of cuts around the actual
adapter selector when there is no intervening slot change. A separate
reentrant client retains the linear receipt while the callback owns
the slot history. Whatever valid history it returns under the same
authority, acknowledgement preserves its latest slot and removes only
the caller's receipt. This framing result alone does not show that
arbitrary reentrant code follows the history transitions. The executable
test installs a successor inside wake or destruction and checks that a
subsequent panic cannot discard it.

### Parker progress across generations

**Proof scope.** A single execution can retain the atomic permission,
publication count and affine notice map through later parks. The
consumer needs fair access to enroll, resume and claim an available
signal or timeout. A completed wait can leave an old notice in flight.
Progress of this consumer need not require delivery of that stale notice.
The SC permission client and the iRC11 proofs of visibility stay
separate because the temporal client cannot import those weak operations.

Every checked cycle operation establishes one step on the same word
and notification authority. An active generation with a signal or
expired deadline eventually returns under fair enrollment, resumption
and final swap. The count of consumed publications then covers every
unmerged publication visible at the initial ready cut, even if later
waits have already started. A signal sent between waits is consumed
on the next park under the separate assumption that the consumer
eventually parks again. A fresh control rejects treating a repeated
release swap as resumption of a sleeping consumer.

### Closing channels with buffered messages

**Proof scope.** The existing closure snapshot tracks every live call
through a registry cutoff. It also has access to the tracked FIFO
payload sequence, so Verus can check that closed reads remove exactly
its head and final discard returns the entire residual sequence.
Conditional progress can compose those facts if the pre-close callers
receive polls or cancellation and a nonempty closed queue continues
to see reads, a batch drain or final receiver drop. Keeping an idle
receiver open forever can retain buffered messages.

The temporal client now composes the two frozen caller sets, the
ordered sequence of payload permissions, both detached observer maps
and an in-flight callback. Calls admitted after the snapshot cannot
extend the original sets. Their reads can consume the residual FIFO.
The checked close operations preserve those permissions on cancellation,
consume the head on a nonempty receive and return the complete residual
sequence on batch drain or final discard. The progress proof assumes
fair callback visits and returns, service for each old caller and a
read or disposal input while buffered messages remain. Its terminal
state excludes pending observer permissions, buffered values and
private offers from the cutoff. A control rejects crediting a receive
cancellation as a payload-consuming operation.

## Poll diagnostics

The [iRC11 poll event client](../crates/verus-memory/irc11/poll_meter.rs)
checks one relaxed increment on an arbitrary dense counter history. The
latest counter advances by one, wrapping to zero at the pointer-width
maximum. No ordering between different counters is inferred. Source
checks distinguish poll entry, budget deferral and explicit yields. The
[diagnostics test](../crates/ritsu/tests/diagnostics.rs) measures their
separate totals in an isolated process. The thread-local Cell and guard
destruction remain Rust assumptions. A cooperative regression unwinds
through an unconstrained poll with no outer budget left and requires the
very next checkpoint to yield.

### Detaching buffered values with failing destructors

The same checked visit and failure selection loop used for callbacks
can process payloads after the last receiver detaches its batch.
It preserves the first failure and continues with independent unwind
scopes. On an existing unwind, every secondary failure is isolated.
This reasoning assumes Rust's standard consuming iterators visit each
item once and no single destructor aborts or double-panics internally.
The queue lock is released before any of those destructors run.

The channel test uses two failing values. Each destructor records whether
it entered on an active unwind and raises a new failure only on normal
entry. That makes an unguarded collection drop observable without
aborting the test process. Cases cover previously sealed FIFO, priority,
final broadcast reader and a slow broadcast reader leaving behind a
subscriber with no interest in its prefix.

For FIFO, `channel_disposal.rs::final_receiver` joins the tracked seal and
pointer reclamation to the production visit body. Its outcome log
corresponds position by position to the pre-close values, including
the case where a producer sealed the channel earlier. It proves
selection of the earliest reportable failure and disposal obligations
for the rest. This composition takes callback results as inputs and
returns the detached observer maps to their separate dispatch client.
Priority and broadcast use the same visit loop with separate proofs
for their physical representations.

The [broadcast proof](../crates/ritsu/proofs/fanout_disposal.rs)
couples the cursor inventory to disposal. Departure of the final
receiver detaches all saved references. An earlier departure at the
first boundary transfers only the prefix with no remaining readers.
The proof checks the order of visits and failure handling for both
paths. A released reference may still have clones held by consumers.
The [watch proof](../crates/ritsu/proofs/watch_replace.rs) tracks the
current slot, displaced reference and rejected candidate across edits
with a stale snapshot. Both rely on standard Arc semantics, mutex
serialization and callback outcomes supplied to the proof.

The slow-reader path also checks the maximal released prefix against
the actual deque. The loop can be verified directly because the count
immediately after an item is the next boundary. A nonempty suffix has
a nonzero head count. Each removed boundary had zero interested
readers, and the returned values appear in their original order.
The Loom race covers simultaneous departure at distinct boundaries.

The priority queue uses a different physical representation. For its
cleanup, Verus can establish ordered iteration by repeated extraction
from the detached B-tree. `priority_disposal.rs` relates the resulting key
sequence to the original domain, with one failure observation per
priority and payload pair. This assumes `BTreeMap::into_values`
follows the same order as repeated minimum removal and transfers each
value once. The production path does not materialize an intermediate
vector.

### Cancelling unpublished sends

Cancellation may own both the last waker reference and a private value.
If destroying the observer unwinds through automatic field cleanup, a
second failure in the value destructor can abort the process. Withdrawal
finishes under the queue lock. After unlocking, the sender now visits
its callback and its value in separate scopes, preserving failure order.
The same rule covers a selected FIFO sender forwarding capacity, and
rendezvous offers abandoned before acceptance.

The two-step trace is small enough to instantiate the existing visit proof.
The correspondence assumes `Wake`, value destruction and catch boundaries
as for batch disposal. Destroying a never-polled Rust future and a double
panic within one user callback remain outside this claim.

`cancel_and_retire` composes the suspended FIFO operation with this trace.
It consumes exactly that writer's tracked private permission, preserves
the buffered FIFO and other offers, and relates the removed or forwarded
observer to the first visit. The private payload is the last visit even
when its observer failed. The returned ghost identities are proof
witnesses, not live wakers.

For rendezvous, `abandon_offer` checks both production map withdrawals
on arbitrary valid writer and offer maps. Observer membership can be
a proper subset after close. A live offer consumes its own tracked
permission. A previously matched offer has no private permission, so
the final visit receives an empty option. Every peer retains its own
registration, value and permission.

Priority, rendezvous and mailbox senders protect the input before first
poll and across budget checks. The checked input transfer clears the guard
before handing the message to a send operation. On a full queue, priority
and mailbox senders rearm the guard with the returned value before the
next budget check. A rendezvous offer owns its input after publication.
The retry proof assumes a full queue returns the same value and that no
user code runs between these transfers.

Priority and mailbox senders retain a value while awaiting a listener.
That wait owns the listener and the value together. On cancellation
the same guarded visit mechanism destroys the listener first and the
value second. A resumed sender takes the value back before this cleanup.
The [ownership proof](../crates/ritsu/proofs/channel_disposal.rs)
calls the [production slot transfer](../crates/ritsu/src/channel/wait_input.rs)
twice. The first transfer leaves the input in place. Even on a failed
listener visit the second transfer owns the complete input. On resumption
the caller recovers the unique private permission and the listener stays
with the wrapper. The proof represents inline input ownership with a
linear pointer permission. It materializes both actions before replaying
the callback results, assuming callbacks cannot access the private slots.
The source check pins the wait, callback order and disarm branch.
Tests exercise both paths with the final observer reference and failing
input disposal. No heap allocation is added to this wait.

The mailbox receiver also uses independent scopes for each of the
seven detached slots. Verus can compose the packed-slot discard theorem
with the checked visit loop, given the array iterator's fixed position
order. This assumes a consuming array iterator visits all seven slots,
including empty slots. The projection needs no ordering assumption
among the user destructors beyond that slot order.

### Final owned lock reference

An owned mutex or read/write lock call can hold the final reference
before its first poll, while selected, or in the returned guard. The
constructors capture that reference before constructing the async block.
Queue admission is still lazy. Dropping a pending call first withdraws
its registration. Guard destruction returns the payload or reports the
reader before releasing the owner. An owned writer also returns its
gate permit before releasing the lock.

The [shared guard proof](../crates/ritsu/proofs/shared/guard_restore.rs)
checks the final payload transfer through the production owner slot.
During an unwind the guarded adapter receives the lock reference.
Ordinary field drop keeps it otherwise, so a lone payload panic remains
observable. Both routes consume the same final allocation permission.
The [mutex](../crates/ritsu/proofs/mutex.rs) and
[writer](../crates/ritsu/proofs/turnstile.rs) clients enter this step
after restoring the payload. This is a projection of the final release.
It assumes standard Arc destruction, Rust drop order, the current
thread's panic flag and the unwind adapter. A forgotten future does
not run this cleanup.

The [regressions](../crates/ritsu/tests/native_sync.rs) use isolated
processes for a destructor that panics while another failure is active.
They check the original failure and exactly one destructor call for each
owned guard and for cancellation before and after polling. Miri runs the
same cases directly. No additional reference count increment or heap
allocation is required.

The last notification may also trigger the original failure. A
selected callback cancels its own pending call and then panics, leaving
the releasing guard as the sole owner. The mutex and turnstile witnesses
check the cancellation of that exact successor and the absence of a
second notification. The reader and writer cases use separate branches
because a draining writer already holds the permit. The runtime
regression checks all three with a failing payload destructor.

### Generated synchronization histories

The [synchronization properties](../crates/ritsu/tests/sync_properties.rs)
compare live calls with five-client models after every operation.
The mutex and semaphore model distinguishes unpolled, queued, selected
and held calls. It checks permit availability, changes of observer,
exact wake counts, transfer on cancellation and the protected value.
The reader/writer model keeps a blocked writer at the head until old
readers leave. It checks both immediate admission paths after each step.
The listener model treats notification as an edge. A selected listener
can be cancelled without forwarding a permit. The atomic waker model
checks the number of live observer references after every replacement,
take, wake and drop.
The [initializer run](https://github.com/mkusaka/ritsu/actions/runs/52098809021/job/161094638170)
tested 10,000 five-client histories of fallible initializers, including
cancelled turns, retry after an error, publication while queued, and
the observer count after a final set. The [signal run](https://github.com/mkusaka/ritsu/actions/runs/52099535096/job/161096972374)
checked 10,000 histories where a previously selected signal and a stored
signal can coexist. It distinguishes cancellation forwarding from merging
two free signals and counts every retained observer.

The [channel properties](../crates/ritsu/tests/channel_properties.rs)
compare bounded sends and receives to a deque. One outstanding call per
direction can lose to an immediate operation and then reserve its next
unit. The oracle counts references to each input, including unpolled
sends, and checks cancellation, close and the accepted suffix. Exclusive
endpoint traces cancel every pending poll and drain after dropping all
producers. Rendezvous traces keep separate records for private, offered
and accepted messages through withdrawal and acknowledgement. Broadcast
traces maintain a separate cursor for every subscription, including
clones and late arrivals. After each poll, close or drop, the channel
may retain only the unread suffix within capacity. The oracle compares
both reported lag and the exact strong count of every sent value.

A [50,000-case run](https://github.com/mkusaka/ritsu/actions/runs/52098134413/job/161092509222)
also checked bounded MPMC progress with four outstanding calls of
each role. Each poll provides a fresh observer. A checkpoint drives
only those calls that have actually received a wake. Once no such
call remains, a pending writer requires a full FIFO and a pending
reader requires an empty one. Closing must leave no pending calls
after the same loop. The oracle records committed values and their
order without tracking reservations or ticket IDs.

Run `PROPTEST_CASES=10000 cargo test --locked -p ritsu --test sync_properties --test channel_properties`
to increase the sample count. Preserve shrunk failures as regression
tests. The traces are sequential and exclude executor scheduling,
callback reentry and thread races. The Loom tests cover separate
concurrent cases. The generator is a development dependency only.

### Cost of owned lock cleanup

[ABBA](https://github.com/mkusaka/ritsu/actions/runs/52095579585/job/161084269022)
ran on AMD EPYC 9V74 and
[BAAB](https://github.com/mkusaka/ritsu/actions/runs/52095579585/job/161084268734)
on Intel Xeon 6975P-C, each pinned to the lowest available logical CPU.
Both Linux runners used release builds with Rust 1.100.1. Baseline A
was `cdd1a8e6`, B was `21e226e0` with protected owner disposal.
Both used the [same driver](../perf/src/bin/mutex_handoff.rs) with
`--owned`. Each operation retains a lock reference, polls once, reads
one word and drops the guard and future. The times include clock reads.
There is no scheduling or queue contention.

The [raw batches](../perf/owned-guards.csv) have 100,000 operations
each. Discard round zero of every process and pair adjacent processes
by round and operation, 16 pairs per row. Times are medians of batch
means and p99s in ns. Changes are median matched percentages. The last
two columns are means from the same B runs.

| Host | Guard | Mean A | Mean B | Change | p99 A | p99 B | Tokio | async-lock |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| AMD | Mutex | 60.10 | 62.73 | +4.21% | 41 | 60 | 76.17 | 62.95 |
| AMD | Read | 67.61 | 69.70 | +3.40% | 51 | 51 | 75.95 | 62.57 |
| AMD | Write | 80.81 | 82.32 | +1.91% | 70 | 61 | 74.31 | 99.20 |
| Intel | Mutex | 84.49 | 83.22 | -1.61% | 59 | 58 | 97.13 | 94.93 |
| Intel | Read | 106.50 | 108.77 | +2.24% | 81 | 86 | 93.24 | 87.78 |
| Intel | Write | 123.73 | 126.56 | +1.95% | 99 | 101 | 92.98 | 175.12 |

Native acquisitions allocated nothing. The mutex future shrank from
80 to 64 bytes and both reader and writer futures from 112 to 96 bytes.
Guard sizes were unchanged at 16, 16 and 24 bytes. The reader and writer
means increased on both hosts. The mutex p99 increase was visible only
on AMD. The orders ran on different machines, so order and hardware
effects cannot be separated here. Per-operation samples stop before
recording the sample, whereas elapsed time includes the whole loop.

### Rejected out-of-line panic adapter

A second [paired run](../perf/owned-cold.csv) used `21e226e0` as A.
Candidate B `c02333f` moved isolation into a cold, non-inlined helper
and marked the outer destructor inline. Both
[ABBA](https://github.com/mkusaka/ritsu/actions/runs/52095952055/job/161085459387)
and [BAAB](https://github.com/mkusaka/ritsu/actions/runs/52095952055/job/161085459708)
used Xeon 6975P-C hosts with the same driver, compiler, affinity
selection and pairing rules. Across 32 pairs per operation, median
matched mean time increased 1.22% for mutex, 0.15% for read and 0.60%
for write. Mutex p99 rose from 58 to 59 ns and write p99 from 98 to
99 ns. Frame sizes and allocation counts did not change. Keep the
simpler version. This run does not resolve the AMD tail measurement.

### Clock and child cancellation histories

The [timer properties](../crates/ritsu/tests/timer_properties.rs) run
under two stopped clocks. The model keeps absolute deadlines, the first
registration order and the latest observer. A reset or cancellation must
release the old observer, including when another clock is current.
A second trace drives an interval through timeouts and dropped calls.
It checks the operation-first tie rule, the exact number of wakeups and
the next scheduled instant under all three missed-tick policies. The
skip oracle walks the original sequence of deadlines one period at a
time. These traces do not model a running clock or kernel delivery.

The [JoinSet properties](../crates/ritsu/tests/join_set_properties.rs)
use two workers. Each child waits for a private trigger. An abort keeps
that trigger open until collection so only cancellation can finish that
child. A join must match one eligible key and its expected outcome,
regardless of the order in which workers publish. A dropped wait
releases the parent observer. Old handles cannot cancel a new occupant.
After shutdown every captured value has been dropped once. The model
allows the runtime to choose the order among concurrent completions.

Run both with
`PROPTEST_CASES=10000 cargo test --locked -p ritsu --features test-clock --test timer_properties --test join_set_properties`.
The [clock run](https://github.com/mkusaka/ritsu/actions/runs/52096539402/job/161087377269)
and [join run](https://github.com/mkusaka/ritsu/actions/runs/52096736204/job/161088021177)
exercised 10,000 cases per property, with the clock feature enabled
only for the clock run.

### OnceCell cleanup costs

[Raw batches](../perf/once-candidates.csv) compare the synchronized
initializer with `7df3564e` and Tokio using
[fanout](../perf/src/bin/fanout.rs). Each process alternates library
order. Each row contains total nanoseconds for 16,384 operations.
Both implementations reported zero allocations and zero bytes in
these cases. Discard round zero and pair each of the twelve remaining
rounds with the baseline at the same end of the mirrored run. The
percentages below are median paired changes in elapsed time over 24
pairs per host. The two hosts within one run are separate measurements.
The runners used rustc 1.100.1 in release mode without CPU affinity.
Sub-nanosecond differences on the ready path are sensitive to placement.

* [Inlining](https://github.com/mkusaka/ritsu/actions/runs/52098831000)
  compared an outlined miss with forced inlining and a special case for
  trivially droppable work. On two Xeon 8573C runners inlining restored
  cold cost but added 47–57% on ready calls. The trivial case added 24–28%.
* [Dispatch](https://github.com/mkusaka/ritsu/actions/runs/52099220658)
  tried encoding the ready case in an enum or delegating to the fallible
  path. Ready calls grew by 248–430% and 61–73% respectively on EPYC 9V45
  and Xeon 8370C. These variants were rejected.
* [Turn acquisition](https://github.com/mkusaka/ritsu/actions/runs/52099585715)
  compared the outlined miss with inlining the entire turn helper
  (`turn`) and entering the FIFO directly after observing an empty
  cell (`recheck`). Every path rechecks once it owns the turn. The last
  option had the smallest cold cost in this group and preserved ready
  performance.

| Job and host | Variant | New cell, ns | Published cell, ns |
| --- | --- | ---: | ---: |
| 161097135689 EPYC 9V45 | baseline | 73.50 | 1.04 |
| | outlined | 81.12 | 0.93 |
| | turn | 83.86 | 1.03 |
| | recheck | 78.31 | 0.63 |
| | Tokio | 41.13 | 1.14 |
| 161097136019 Xeon 6973P-C | baseline | 85.02 | 0.84 |
| | outlined | 94.35 | 0.84 |
| | turn | 93.99 | 0.84 |
| | recheck | 87.64 | 0.84 |
| | Tokio | 49.79 | 1.12 |

Times are medians of batch means, pooling all eight processes for
Tokio. The recheck path still costs 7.1% and 3.4% more than baseline
by paired cold time. Published reads changed by −31% and +0.2%.
The host variation does not support a general claim of faster reads.
Track the remaining cost of first initialization separately from
read throughput. The benchmark uses a trivial initializer and value.
It does not estimate the cost of unwinding or contention.
