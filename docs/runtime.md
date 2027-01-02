# Worker placement and admission

## Configuration

`Runtime::new(workers, capacity)` needs two positive counts. The
[builder](../crates/ritsu/src/runtime/builder.rs) defaults to available
parallelism (one on lookup failure), 1,024 outstanding tasks per worker,
no stealing and the platform [I/O default](defaults.md).

## Admission and wakeups

[Spawner](../crates/ritsu/src/runtime.rs) tries each worker once from a
rotating start. `spawn_on` pins to one worker. `spawn_preferred` targets
one worker too, but allows stealing if enabled. Only unstarted, movable
jobs can change owners. Once polling starts, a blocked worker stalls its
other started tasks too.

A failed submission returns the future via `SpawnError::into_inner`.
Distinguish `Full`, `Closed` and (for targeted calls) `InvalidWorker`.
A pending task still occupies a place. A wake asks for another poll of
that task, not a new admission.

### Waiting for capacity

`spawn_wait` retries rather than returning `Full`. First attempts can
pass queued callers. Within a line, waiters get retries in order, not
reserved places. A failed retry keeps its position. Poll or drop a woken
waiter: leaving it suspended can delay successors. Dropping a pending
wait forwards its wake and drops the unsubmitted future unpolled.
If every slot is held by a task waiting for another, none may come free.
See the [proof limits](vacancy-proof.md) and [cost discussion](record/runtime.md#waiting-for-capacity).

## Shared remote ownership

Dropping a [remote task](../crates/ritsu/src/runtime/reply.rs) requests
cancellation unless detached. An abort handle can request cancellation
without consuming the join. Neither request interrupts a poll. A result
can still win. Joining distinguishes `JoinError::is_cancelled()` from
`is_panic()`; `try_into_panic` recovers a captured unwind payload.

## Returning admission capacity

On normal worker completion the place is freed before publishing the
result. The worker wakes capacity waiters after publication. See the
[accounting record](record/runtime.md#returning-admission-capacity).

## Shutdown with a deadline

All [shutdown paths](../crates/ritsu/src/runtime/shutdown.rs) close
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

Adding a replacement worker cannot move already polled neighbours off a
blocked owner. [Alternatives and examples](record/runtime.md#why-there-is-no-block_in_place).

## Evidence

[Placement, shutdown, storage and cleanup record](record/runtime.md).

### Skew probe

[See the original entry](record/runtime.md#skew-probe).
