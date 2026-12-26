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

## Work-stealing reservation transfer

[`tests/steal.rs`](tests/steal.rs) models the two-inbox transaction in
[`Spawner::steal`](../src/runtime.rs). Each inbox has capacity one.
A single movable job starts in the source queue with one live reservation.
The source owner tries to claim it while a thief tries to transfer it and
a third thread closes the inboxes in index order and discards queued work.
The thief takes both locks in ascending order, whatever the transfer
direction. The tests explore both directions and a destination already
occupied by an unrelated running job.

Every path releases the job outside the inbox locks. The model checks
that exactly one of local claim, theft or shutdown discard owns cleanup,
that the reservation names the releasing worker, and that both inboxes
finish empty with only the unrelated reservation, if any, still live.

Each scenario allows at most two preemptions. A worker index represents
the production weak pointer, and a single slot represents the deque.
The model combines shutdown and queued cleanup in one thread. It omits
polling, notifications, worker failure, further admission and repeated
steals. The model is a manual abstraction and must track scheduler changes.
