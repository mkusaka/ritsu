# Worker placement and admission

## Configuration

`Runtime::new(workers, capacity)` accepts 1–64 workers and a positive
capacity, with one checked limit of `workers × capacity`. The
[builder](../crates/ritsu/src/runtime/builder.rs) defaults to available
parallelism capped at 64 (one on lookup failure) and a capacity factor
of 1,024. `work_stealing` and `io_driver` keep their signatures but no
longer select a scheduler or driver on the rehearsal branch.

## Admission and wakeups

A [Spawner](../crates/ritsu/src/runtime/public.rs) admits Send futures to
the runtime, not to individual worker capacities. `spawn_on` and
`spawn_preferred` validate the index but do not promise placement. A Send
future may resume on another worker without moving in memory. A blocked
poll is not preempted; runnable neighbors can run elsewhere. Task counters
report the rolls that list the tasks, not the threads polling them.

A failed submission returns the future via `SpawnError::into_inner`.
Distinguish `Full`, `Closed` and (for targeted calls) `InvalidWorker`.
A pending task still occupies a place. A wake asks for another poll of
that task, not a new admission.

### Waiting for capacity

`spawn_wait` waits rather than returning `Full`. When a seat is assigned,
an immediate `spawn` cannot take it. Other free seats remain available.
Poll or drop a notified waiter: an unpolled waiter can hold its reservation
indefinitely. Dropping a wait returns or forwards the seat and drops the
unsubmitted future unpolled. If every admitted task waits for another seat,
none may come free. See the [FIFO handoff and proof limits](core-park-proof.md#retry-admission).

## Shared remote ownership

Dropping a [remote task](../crates/ritsu/src/runtime/public.rs) requests
cancellation unless detached. An abort handle can request cancellation
without consuming the join. Neither request interrupts a poll. A result
can still win. Joining distinguishes `JoinError::is_cancelled()` from
`is_panic()`; `try_into_panic` recovers a captured unwind payload.

## Returning admission capacity

On normal worker completion the place is freed before publishing the
result. The worker wakes capacity waiters after publication. See the
[accounting record](record/runtime.md#returning-admission-capacity).

## Shutdown with a deadline

All [shutdown paths](../crates/ritsu/src/runtime/public.rs) close
admission, including to running tasks. Choose what to wait for:

| Call | Accepted tasks | Wait for workers |
| --- | --- | --- |
| Drop or `shutdown()` | Request cancellation | No limit |
| `shutdown_timeout(limit)` | Request cancellation | Up to `limit` |
| `shutdown_background()` | Request cancellation | Detach immediately |
| `shutdown_graceful(grace, limit)` | Allow up to `grace` to finish, then request cancellation | Up to `limit` after grace |

Graceful shutdown panics on a worker of the same runtime. Timed shutdown
skips the calling worker, including in the report. Other workers still
running at expiry are detached and listed in `ShutdownTimeout::workers()`.
They keep their tasks until they can clean up on their own thread. A
thread-local destructor can block a join even after the worker loop exits.
A duration beyond the clock's range gives no deadline.

### Waits that a blocked task makes endless

Bound the wait **before** shutdown too. Aborting a child stuck in a poll
does not complete its join, so a group waiting for that child may never
reach the shutdown call. See [supervision](futures.md#supervision).

### A waker must not block

If you supply a custom `Waker`, make its wake methods and destructor return
quickly. Do not wait for another task or perform blocking I/O there; signal
work that can run separately. A slow callback delays later notifications on
that thread. The shared replacement candidate's lookout invokes detached
I/O and timer wakers inline, so a slow callback there also delays its next
sample and any call to a parked helper. Tokio 1.55.0, the locked version,
also calls readiness wakers inline: its [I/O driver](https://docs.rs/tokio/1.55.0/src/tokio/runtime/io/driver.rs.html#245-264)
dispatches to [`ScheduledIo::wake`](https://docs.rs/tokio/1.55.0/src/tokio/runtime/io/scheduled_io.rs.html#251-301),
which calls [`WakeList::wake_all`](https://docs.rs/tokio/1.55.0/src/tokio/util/wake_list.rs.html#65-72).

For timed and background shutdown, a helper or exiting worker can run
admission wakers. If thread creation fails, the caller can run them and
exceed its deadline. Plain shutdown and drop can also run them on the caller.

## Shared blocking pool

Use `blocking::spawn` for synchronous work. Its process-wide pool is not
joined by runtime shutdown. Dropping the result cannot interrupt running
code. For explicit ownership use [blocking::Pool](../crates/ritsu/src/blocking.rs);
its shutdown drains and joins, so call it from outside the pool.

### Shared blocking worker admission

The [shared pool](../crates/ritsu/src/blocking/shared.rs) separates general,
file and resolver work. Raising the general limit can start workers for
already queued jobs. A failed resize launch leaves the backlog intact;
progress still needs workers to run and jobs to return. See the
[proof and test record](record/runtime.md#shared-blocking-worker-admission).

### Why there is no block_in_place

The moving core can help a blocked worker, but it still cannot preempt the
poll or move a pinned local task. For intentional blocking use the blocking
pool. The [earlier alternatives](record/runtime.md#why-there-is-no-block_in_place)
refer to the fixed core.

## Evidence

[Placement, shutdown, storage and cleanup record](record/runtime.md).

### Skew probe

[See the original entry](record/runtime.md#skew-probe).
