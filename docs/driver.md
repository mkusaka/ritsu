# Worker-driven readiness

> Historical fixed-core design. This rehearsal uses [a shared runtime queue](io.md#linux-placement-decision) and [caller-driven local waits](local-executor-new-core.md).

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
