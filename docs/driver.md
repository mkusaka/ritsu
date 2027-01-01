# Worker-driven readiness

This page records the fixed driver. The [switch rehearsal](task-core-stage2.md) uses one runtime queue and lazy private/process queues instead. Its registration obligations are in [core readiness](core-readiness-proof.md).

## Decision

On Linux and macOS a worker can wait in its own epoll or kqueue. A started
task stays on its owner, so that owner can handle readiness without a
second thread waking it. This costs a private queue and sometimes a change
of socket registration. The shared reactor still runs. See [selection and
fallback](defaults.md) and the [alternatives](record/driver.md#decision).

## Parking

The [poller](../crates/ritsu/src/io/worker.rs) chooses a plain sleep when
it has neither sockets nor timers. It publishes that choice before trying
to park. An existing [notification](../crates/ritsu/src/io/parker.rs)
prevents sleep. A notifier that finds the owner parked wakes the
[plain sleeper](../crates/ritsu/src/io/plain.rs) or interrupts the queue.
With a healthy queue the owner can sleep until an event, an interrupt or
the next timer. With a failed queue it checks the token and timers in a
loop with 1 ms sleeps instead of relying on interrupts.

### While the owner is busy

With no registrations the turn check skips even the clock read. Otherwise
the poller checks for work after 255 such turns or at the first turn check
at least 50 µs after the previous service, whichever comes first. With
only timers the busy check needs no kernel event wait. These thresholds
cannot bound a user poll, destructor or callback. The [executor](../crates/ritsu/src/executor.rs)
rechecks its stop condition after a check that could have run wakers.

## Timers

A [timer](../crates/ritsu/src/io/time.rs) follows the thread polling it.
On a move the new registration comes first. Without a worker driver the
normal clock uses the process timer thread. After a sleep the owner ends
its park before callbacks, dispatches events and expires timers against
the time sampled on return. A blocking callback can still delay delivery.

## Timed waits outside of the driver

[TimedCondvar](../crates/ritsu/src/timed/condvar.rs) tries a private alert
on macOS for timed waits. If unavailable, or on other platforms, it uses
the standard condition variable. This is not a hard deadline. See the
[macOS comparison](record/driver.md#timed-waits-outside-of-the-driver)
and [shutdown exceptions](runtime.md#shutdown-with-a-deadline).

## Sockets that move

For a movable registration a wait on a different owner can move the socket
to that owner's queue once. A further change, or a move to a thread without
a private queue, settles it on the shared reactor. The new registration
must succeed before the old one is removed. A failed move returns an error
and preserves the old registration. When an owner leaves, the driver
notifies readers and writers to retry and evicts its timers.

Readiness is not connection success. The [socket path](../crates/ritsu/src/io/socket_ops.rs)
checks the pending error and peer address. For multiple addresses the
[staggered race](../crates/ritsu/src/io/connect.rs) keeps the first attempt
and its original deadline when starting a second one. It only builds the
set of concurrent attempts when they overlap. See [I/O cancellation](io.md).

## Socket removal during delivery

A write event could make the owner drop the last **read** waker. Started tasks
cannot move in this core. In `LocalExecutor::dispatch`, a self-wake is still
`Notified` during the look between poll and `Pending`. If that destructor
waits for the next poll, the owner cannot put the task back in its FIFO.

`PollState` owns its listener queue. An ordinary borrowed read cancels its
listener on drop. But forgetting a pending read leaves the waker in the
socket's `Interest`. Dispatch upgrades a weak reference under the registry
lock, then releases that lock. If another thread drops or extracts the
socket during write notification, dispatch can have the last reference.

After invalidating the key, `Home::remove` checks for another strong
reference. If there is one, the removing thread detaches abandoned borrowed
listeners on both sides and drops their wakers outside the locks. Exclusive
teardown rules out a live borrower. This adds one count read at teardown,
not on readiness or dispatch. Moving a live registration does **not** retire
its listeners. This cannot protect against a callback already selected by
an event, or make an arbitrary blocking callback return.

The [native replay](../crates/ritsu/src/io/removal_tests.rs) holds dispatch
in a write callback while another thread drops, extracts, promotes, evicts
or fails the queue and retires the socket. It checks both owned and forgotten
borrowed waits. The [destructor](../crates/ritsu/src/io/removal_probe.rs)
waits for the owner's next poll, reporting a wrong-thread drop instead of
hanging. With the original removal body both listener implementations failed
on the forgotten read. Run `cargo +stable test --locked -p ritsu --lib removal_during_delivery`
with and without `--features inline-readiness`. These are schedule tests;
the [registration proof](io.md#registration-proof-boundary) does not prove
reference lifetimes or callback progress.

## Watchdog

The shared reactor samples active owners at 10 ms intervals. If an attended,
unparked owner has not advanced its service counter and still has work,
the reactor can help. It restores an interrupt it takes for the owner.
This can deliver notifications, not run a blocked owner's tasks. It needs
the reactor itself to make progress.

## What is checked

[Worker tests](../crates/ritsu/src/io/worker_tests.rs) cover moves, failure
and owner exit. [Timer tests](../crates/ritsu/src/io/deadline_tests.rs)
exercise movement and relief. [Loom](../crates/ritsu/loom/tests/io_driver.rs)
checks bounded races, not kernel delivery. See the [evidence inventory](record/driver.md#what-is-checked)
and [measurement record](record/driver.md#measurement).

### Migration proof boundary

[Overlapping registrations and assumptions about delivery](record/driver.md#migration-proof-boundary)

### Private driver token visibility

[Memory ordering checks and their limits](record/driver.md#private-driver-token-visibility)

### Competition on fixed endpoints

[Replay with competing waiters](record/driver.md#competition-on-fixed-endpoints)

### 128 live sockets on Linux

[Linux load measurements](record/driver.md#128-live-sockets-on-linux)
- <a id="measurement"></a>[Measurement](record/driver.md#measurement)
