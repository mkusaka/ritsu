# Worker placement and admission

**This branch rehearses the [replacement](task-core-stage2.md).** The fixed core is not an option in this build. The owner has not approved adoption.

## Configuration

`Runtime::new(workers, capacity)` accepts 1–64 workers and a positive capacity.
Their product must fit in `usize`. The [builder](../crates/ritsu/src/runtime/builder.rs)
uses available parallelism (one on lookup failure, capped at 64) and 1,024 per worker.
`work_stealing` and `io_driver` are compatibility settings with no effect.

## Admission and wakeups

All workers share the product as **one** limit. A wake requests another poll,
not another place. A started `Send` task can resume on any worker, but never
runs twice at once. Do not use thread identity or thread-local data as task
identity. Use `LocalExecutor::spawn_local` for a task tied to its caller.

`spawn_on` and `spawn_preferred` check the index and then submit as `spawn`
does. A rejected submission returns the unpolled future via `SpawnError::into_inner`.
Distinguish `Full`, `Closed` and (for indexed calls) `InvalidWorker`.
`outstanding_on` samples the live tasks listed by one worker, not the tasks
it is polling. The total samples these lists in succession.

### Waiting for capacity

**Open incompatibility:** the [room](../crates/ritsu/src/core/room.rs) assigns
returned capacity to a waiter before waking it. The fixed core offered a retry
and let a competing submission use the place first. A waiter that is neither
polled nor dropped can hold the place even if its waker panics. Ten unchanged
[admission tests](../crates/ritsu/tests/spawn.rs) expose this difference. It is
not an approved change to the public contract.

## Blocking a worker

**Open incompatibility:** if all workers block inside polls, none can drive the
runtime queue. A worker waiting synchronously for its own timer or socket can
wait forever. The [lookout proposal](task-core-blocked.md) is not active in this
build. Offload blocking operations rather than waiting inside a poll.

## Shared remote ownership

Dropping a [remote task](../crates/ritsu/src/runtime.rs) requests cancellation.
`detach` leaves it running. Both abort handles use weak references. A move
passes the execution right, not ownership of the future to a new allocation.
See [task state and rights](task-core-prototype.md).

## Returning admission capacity

A task holds capacity until cleanup. A completed result waiting for its caller
holds no capacity. A worker does not transfer a second charge when it takes a
runnable task from another queue. The [room proof](../crates/ritsu-core-proto/proofs/room.rs)
checks allocation and return rules, not the retry contract above.

## Shutdown with a deadline

All [shutdown paths](../crates/ritsu/src/core/runtime.rs) close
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
A poll in progress cannot be interrupted. A
thread-local destructor can block a join even after the worker loop exits.
A duration beyond the clock's range gives no deadline.

### Waits that a blocked task makes endless

Bound the wait **before** shutdown too. Aborting a child stuck in a poll
does not complete its join, so a group waiting for that child may never
reach the shutdown call. See [supervision](futures.md#supervision).

### A waker must not block

A blocking waker can delay the delivery of later notifications. The
[shutdown review](task-core-shutdown.md) distinguishes the verified roll and
retirement transitions from assumptions about worker exit and callbacks.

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

Another worker can run a queued neighbour, but cannot interrupt the running poll. [Alternatives and examples](record/runtime.md#why-there-is-no-block_in_place).

## Evidence

[Placement, shutdown, storage and cleanup record](record/runtime.md).

### Skew probe

[See the original entry](record/runtime.md#skew-probe).
