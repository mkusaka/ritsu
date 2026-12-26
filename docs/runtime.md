# Fixed-owner runtime

```rust
use ritsu::{LocalExecutor, Runtime};

let runtime = Runtime::new(2, 64).unwrap();
let mut children = runtime.group();
children.spawn(async { 21 }).unwrap();
children.spawn(async { 34 }).unwrap();
let results = LocalExecutor::new().run_until(children.join_all());
assert_eq!(results, [Ok(21), Ok(34)]);
runtime.shutdown();
```

Each OS thread drives one FIFO local executor. An admitted future is polled and
destroyed on that worker. The runtime does not change CPU affinity or migrate
tasks. Cross-thread submission requires a Send + 'static future and output.
Use a standalone LocalExecutor for non-Send work.

## Admission and wakeups

- Runtime::spawn or a cloned Spawner starts at a rotating worker and tries each
  shard once. Spawner::spawn_on targets one worker. A failed submission drops
  the supplied future on the caller and returns Full, Closed or InvalidWorker.
- Each accepted task reserves a slot from enqueue through payload destruction,
  including time waiting for a notification. Completed results retained by
  callers are outside the bound. Dropping or aborting a handle requests cleanup
  and does not synchronously restore capacity.
- The inbox mutex serializes admission, waiter registration and closure. A
  worker admits at most one job per root poll. It re-notifies the root if the
  inbox still contains work. The executor also services a local runnable.
  Existing tasks wake through the executor queue even when all slots are full.
- Polling a child, waking a waiter and dropping a discarded queue happen outside
  the inbox lock. The relaxed cursor chooses a starting index only. Publication
  uses mutex synchronization and the one-shot channel.

## Cancellation and shutdown

Dropping RemoteTask or calling abort closes the cancellation channel. A poll
already underway may complete. With unwinding enabled, a panic in a submitted
future's poll resolves the join as Cancelled. Panics in destructors or external
wakers may still terminate a worker. Its owner guard closes that shard.

TaskGroup owns children with a common result type. Dropping it requests
cancellation. Use abort_all followed by join_all to wait for cleanup in
submission order. Dropping the join future also cancels outstanding children.
This is an owned scope and does not permit borrowing stack data.

Shutdown closes each inbox, requests worker exit and joins threads. A worker
invoking shutdown on its own runtime skips its own join and exits after it
returns control. External spawners cannot revive a closed runtime. Shutdown
cannot interrupt a blocking poll. Avoid circular waits and keep runtime
ownership outside its tasks.

## Evidence and limits

Run `cargo nextest run -p ritsu --test runtime` for admission, cross-thread
notification, owner-thread destruction, cancellation, group and shutdown
tests. These are executable checks. The complete worker protocol, OS
scheduling, destructor behavior and progress remain outside the current
mechanized proofs. The baseline uses mutexes and per-job allocations.
