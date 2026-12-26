# Single-owner park and wake model

This standalone workspace checks the conditional notification protocol in
[`Queue::wait` and `Queue::publish`](../src/executor.rs). Run it from the
repository root with its own dependency lockfile.

```sh
cargo test --locked --manifest-path crates/ritsu/loom/Cargo.toml --target-dir .tools/park
```

One owner calls `wait` once on an initially empty queue. Separate tests race
that wait against a root wake, a task enqueue, and both publishers together.
Testing each publisher alone prevents a second notification from masking a
missed wake. Loom detects deadlock if the owner stays asleep after publication.
After the publishers finish, the tests also check that the parked flag is
clear, the task remains queued if published, and a published root wake was
either consumed by the owner or retained for its next iteration.

## Assumptions and limits

- Only the owner waits. A single parked bit and `notify_one` rely on this.
- All predicate changes and snapshots of the parked bit use one mutex.
  Condition-variable wait registers the waiter and releases the mutex
  atomically, then reacquires it before returning. Notification happens
  after unlocking. An early publication persists in the predicate.
- There is at most one publication of each kind. A boolean represents
  queue nonemptiness because no task is removed during this experiment.
- The model mirrors the production code manually. Keep both in sync.
  It checks bounded schedules under Loom's synchronization semantics.
  It does not inject spurious wakeups, exercise repeated park cycles, or
  establish production scheduler fairness or end-to-end liveness.
