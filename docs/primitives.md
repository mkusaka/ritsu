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
| Parker::park | Blocking call on one consumer | One coalesced signal | A timeout consumes a signal only if observed under the lock |

Event broadcasts detach the entire current listener map under the mutex.
A subscription created during callback execution belongs to the next batch.
CancellationToken combines the event with a sticky atomic flag. It subscribes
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
or dropping selected waiters.

## Verification boundary

The semaphore invariant is `free + reserved + owned = capacity`. Reserved
counts removed tickets awaiting observation or redelivery. The
[permit proof](../crates/ritsu/proofs/permits.rs) checks the production
`release_credit` decision and verifies conservation on observation,
permit return and cancellation of a selected waiter. Returning one credit
implies free is strictly below the machine maximum, even at maximum capacity.
Notify also uses the decision after checking for a buffered signal, but
the fixed-capacity invariant applies only to the semaphore.

The proof assumes accurate counts, exclusive ownership of the returned credit,
and zero free credits while waiters exist. It does not verify the ordered map,
Rust destruction, lock synchronization, or notification delivery. The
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
blocking OS guard across a cooperative suspension. Mutex moves the
protected value into its guard and restores it before waking the next
waiter. Its address may change. The uncontended path uses two short
standard mutex regions, with registration moved off the fast path.
Contended grants follow registration order. A cancelled selected waiter
forwards the reservation to the oldest remaining waiter. Dropping an
unselected waiter removes only its ticket.

RwLock serializes admission using the native FIFO semaphore. Each reader
owns a private Arc clone. A writer holds the turnstile while draining
older readers. Later readers cannot bypass it. The writer takes the value
only at reference count one and uses Arc::get_mut for mutation. Cancelling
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
  operations check the cooperative budget before their first side effect.
- Explicit close or final sender drop rejects further sends and allows
  draining. Final receiver drop discards the remaining items outside the
  lock. Dedicated workers use recv_blocking. Cooperative tasks use recv.
- Async waiters subscribe under the state mutex and retry before sleeping.
  Read and write flags suppress unnecessary broadcasts. A redundant wake is
  harmless. Slow waiters can starve because concurrent retries are unordered.
- The file drivers use the same channel, including blocking receive and
  terminal inbox draining. The counter example exercises async backpressure.

## Evidence by component

| Component | Executable and model evidence | Boundary and remaining checks |
| --- | --- | --- |
| AtomicWaker | Actual replacement and take in the one-shot witness. Loom covers registration versus publish | Single observer, callback identity and lock delivery assumed |
| WaitQueue, Notify | [Fresh ticket and redelivery](../crates/ritsu/proofs/wait_queue.rs), abstract map cancellation round trip | B-tree selection, matching a live ticket and fairness remain open |
| Event, Parker | Reentry, cancellation, wake buffering and timeout tests | No complete event or timed park refinement |
| Mutex | [Withdraw, restore](../crates/ritsu/proofs/locks.rs), Loom interleavings and native FIFO cancellation tests | Queue dispatch, borrow lifetime, destructor ordering and starvation freedom remain open |
| RwLock | Same transfer and shared count predicate, tests for reader drain and cancelled writer | Count-to-reader correspondence and turnstile service assumed |
| Semaphore | Credit model and executable handoff, Loom cancellation versus grant | Queue and eventual service assumptions above |
| SPSC, MPSC, MPMC | [Push, pop, seal and typed capacity-two history](../crates/ritsu/proofs/channel.rs), thread and cancellation tests | Topology wrappers, wait flags, endpoint destruction and arbitrary histories remain open |
| Barrier | Reuse and withdrawal tests | Generation progress and refinement open |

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
| Mutex write then read | 1.002 (0.984–1.161) | 1.134 (1.083–2.166) |
| RwLock write then read | 5.955 (5.810–6.150) | 5.969 (5.879–9.296) |
| Acquire and drop owned permit | 1.408 (1.350–1.524) | 2.017 (1.955–3.689) |
| Try send then receive | 0.891 (0.862–1.246) | 2.594 (2.538–8.379) |
| Async send then receive | 1.960 (1.884–2.121) | 3.299 (3.230–3.413) |

The channel cases use a capacity of 64 and one producer and consumer using
MPMC endpoints. These medians do not characterize contention or prove a
speedup. Measure tails, allocations, competing writers, concurrent channel
loads, unbounded growth and each waiter separately before promotion.
