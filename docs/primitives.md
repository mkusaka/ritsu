# Synchronization and channels

Use [`ritsu::sync`](../crates/ritsu/src/sync.rs) for locks, permits and
signals. Use [`ritsu::channel`](../crates/ritsu/src/channel.rs) for messages.
The [old introduction](record/primitives.md) is wrong about channel exports.
`primitives` is private. Its internal registration types are not a public API.

## Which signals survive?

| If you need… | Use | What a late waiter sees |
| --- | --- | --- |
| A broadcast to current listeners | [Event](../crates/ritsu/src/primitives.rs) | Nothing. Call `listen` **before** checking the condition. Registration happens at the call, not the first poll. |
| One wake to keep for later | [Notify or AutoResetEvent](../crates/ritsu/src/primitives/signals.rs) | One stored signal at most. Signals already assigned to other waiters are not available. |
| A gate | [ManualResetEvent](../crates/ritsu/src/primitives/reset.rs) | Open until reset. Reset cannot revoke a release already granted. |
| A change since subscription | [VersionedEvent](../crates/ritsu/src/primitives/versioned.rs) | The newest revision. Subscription starts at the current revision. After close, `changed` returns `None` once the final revision is seen. |
| A permanent stop request | [CancellationToken](../crates/ritsu/src/sync.rs) | Cancellation stays set. Dropping a wait neither clears nor raises it. Tasks must act on the request themselves. |

`Event::notify_all` detaches the current batch. Listeners added by a callback
wait for another broadcast. If a wake panics, notification finishes the batch
before resuming the first panic. This does not make a callback that blocks
safe. See [listener evidence](record/primitives.md#listener-completion-and-callback-failure),
[reset proof](../crates/ritsu/proofs/reset.rs) and [revision proof](../crates/ritsu/proofs/versioned.rs).

## Permits and cancellation

A [Semaphore](../crates/ritsu/src/primitives.rs) has a fixed supply. Free
permits, grants reserved for selected waiters and permits held by callers
together account for that supply. `available_permits` counts only the first
group. A semaphore created with zero permits cannot grant one.

Semaphore and Notify queue when a poll registers for lack of a free unit.
A budget-only deferral does not register. Selection gives the
oldest waiter a grant **before** its callback runs. A new caller cannot
steal it. Dropping a queued wait removes its ticket. Dropping a selected
wait passes the grant on or returns it to storage. Notify merges a returned
signal with any stored one. Dropping an `OwnedPermit` returns one permit.

An exhausted cooperative budget can defer taking a free permit but does
not delay collecting an existing grant. See the [credit proof](../crates/ritsu/proofs/credit.rs),
[service assumptions](../crates/verus-async/temporal/ownership.rs) and
[Loom races](../crates/ritsu/loom/tests/credit.rs). The proof needs live
waiters to retain their tickets. Progress needs callbacks to return and
selected waits to be polled or dropped. Keeping a selected future alive
without polling it can withhold a resource indefinitely. Forgetting a
queued wait can have the same effect once selected. See the [grant history
and dispatch boundaries](record/primitives.md#semaphore-grant-histories).

## Mutex value storage

A [Mutex](../crates/ritsu/src/sync/locks.rs) hands the guard a box, so the
value stays at the same address. Dropping the guard restores the box and
can reserve the lock for the oldest waiter. Cancelling that wait passes on
the reservation. Forgetting a guard leaks the value and blocks later locks.
There is no poisoning: after unwinding, the next owner can see a partially
updated value. [Reservation proof](../crates/ritsu/proofs/mutex.rs) and
[storage comparison](record/primitives.md#mutex-value-storage).

## Shares of RwLock

[Readers and writers](../crates/ritsu/src/sync/locks.rs) share one FIFO.
Readers at the front can enter together. Later readers cannot pass a queued
writer. Each reader holds an `Arc`; a writer needs exclusive access. Do not
await a second read while holding the first: a writer between them can wait
for the first read while blocking the second. Dropping a pending request
releases its place or share. [Share proof](../crates/ritsu/proofs/rwlock.rs)
and [ownership record](record/primitives.md#shares-of-rwlock).

## Conditions and initialization

[Condvar](../crates/ritsu/src/sync/initialization.rs) registers before
unlocking and reacquires the mutex before returning. Check the predicate
under the lock after each wake. Cancellation while waiting does not give
you back a guard. `notify_one` stores nothing if nobody waits.

[OnceCell](../crates/ritsu/src/sync/initialization.rs) publishes one
successful initialization. If the initializer fails, unwinds or is dropped
before success, another caller can try its own initializer. External effects
are not rolled back. Recursive initialization of the same cell deadlocks.
[Initialization proof](../crates/ritsu/proofs/initialization.rs).

## Groups and phases

- A [Barrier](../crates/ritsu/src/sync/groups.rs) counts a wait from its
  first poll. Cancellation withdraws an arrival only in the open round.
  The last arrival leads. Starting another round cannot undo a release.
- A [Phaser](../crates/ritsu/src/sync/phaser.rs) counts parties. Dropping
  `arrive_and_wait` leaves the arrival in place. Dropping the party removes
  it and may complete the phase.
- A `CountdownLatch` stays open at zero. For a `WaitGroup`, create each
  worker guard before starting its work. Dropping the guard finishes that
  unit. Dropping the wait does not finish any work.

[Group proof](../crates/ritsu/proofs/groups.rs) and [phase proof](../crates/ritsu/proofs/phaser.rs).

## Concrete send and receive futures

[Buffered channels](../crates/ritsu/src/channel.rs) offer one or many
producers and consumers. Bounded capacity must be positive and less than
`usize::MAX`. Unbounded queues still need memory. FIFO is the order of
committed pushes, not the order in which send futures were created.

A failed `try_send` returns the value. Dropping a pending buffered send
drops its value. Dropping a pending receive consumes nothing. Closing or
losing the last sender rejects further sends but allows draining. Losing
the last receiver discards the remaining values. Use blocking receives on
dedicated threads, not on a worker needed to make the sender run.

The [old starvation warning](record/primitives.md#channels-and-integration)
misses the [overdue reservation](fair-queue.md): after a selected waiter
loses a retry, new callers cannot take its share again. Selection alone is
still not a grant. [Future evidence](record/primitives.md#concrete-send-and-receive-futures).

## Other channels

| Channel | When delivery or cancellation matters |
| --- | --- |
| [Rendezvous](../crates/ritsu/src/channel/rendezvous.rs) | Zero buffering uses a separate constructor, not `bounded(0)`. A receive takes the offer. Dropping the send withdraws it only if it was not already taken. |
| [One-shot](../crates/ritsu/src/channel/oneshot.rs) | One send consumes the sender. It returns the value if the receiver is gone. |
| [Priority](../crates/ritsu/src/channel/priority.rs) | Higher bytes first, FIFO for ties. Sustained higher priorities can starve a value. Waiting senders do not queue by priority. |
| [Broadcast](../crates/ritsu/src/channel/fanout.rs) | Each receiver has its own cursor. A slow one gets `Lagged` with a count, then resumes at the oldest retained value. |
| [Watch](../crates/ritsu/src/channel/fanout.rs) | Only the latest value is retained. Updates can coalesce. |
| [Actor](../crates/ritsu/src/channel/actor.rs) | A closed mailbox can reject a request. A missing reply after acceptance does not tell you whether the actor acted. |
| [Byte pipe](../crates/ritsu/src/channel/pipe.rs) | One reader and one writer. A pending single read or write moves nothing. The reader drains before EOF. Losing the reader breaks writes. |

See [rendezvous](../crates/ritsu/proofs/rendezvous.rs), [priority](../crates/ritsu/proofs/priority.rs),
[fan-out](../crates/ritsu/proofs/fanout.rs), [actor](../crates/ritsu/proofs/actor.rs)
and [pipe](../crates/ritsu/proofs/pipe.rs) proof clients. These check selected
state changes, not arbitrary Rust callbacks, destructor execution or OS
scheduling. [Full record](record/primitives.md) includes models, tests,
negative checks and measurements.

## Channel contention

[Contention measurements](record/primitives.md#channel-contention).

### Capacity-one retry cost

[Single-slot comparison](record/primitives.md#capacity-one-retry-cost).

### Combined drain reservation experiment

[Drain experiment](record/primitives.md#combined-drain-reservation-experiment).

### Opt-in local handoff probing

[Handoff comparison](record/primitives.md#opt-in-local-handoff-probing).

## OnceCell cleanup costs

[Initializer comparison](record/primitives.md#oncecell-cleanup-costs).

## Rejected out-of-line panic adapter

[Adapter comparison](record/primitives.md#rejected-out-of-line-panic-adapter).
