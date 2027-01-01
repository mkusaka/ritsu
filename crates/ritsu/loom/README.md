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
clear and each publication was either consumed exactly once or retained for the next iteration.

## Assumptions and limits

- Only the owner waits. A single parked bit and `notify_one` rely on this.
- All predicate changes and snapshots of the parked bit use one mutex.
  Condition-variable wait registers the waiter and releases the mutex
  atomically, then reacquires it before returning. Notification happens
  after unlocking. An early publication persists in the predicate.
- The publisher races use at most one publication of each kind. A boolean represents
  the presence of the single task, which the owner can pop once. A separate test
  delays notification after releasing a signal and lets the owner wait again.
- The model shares turn selection and the release-before-notification helper with
  production. Its mutex protocol is a manual abstraction under Loom's synchronization
  semantics. It does not cover native readiness waits, arbitrary park cycles,
  production scheduler fairness or end-to-end liveness.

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

## Future sets and shared futures

[`tests/futures.rs`](tests/futures.rs) compiles the production sources
[`set.rs`](../src/future/set.rs) and [`shared.rs`](../src/future/shared.rs)
instead of a model. Both import their mutex and flag from a small `sync`
module, which the test replaces with Loom types. No protocol step is copied,
so the tests cannot drift from the implementation.

The tests race wakes with polls, removal and replacement of a child, drops of
the set, drops of the driving and of the last clone, and panics during a
poll. The futures signal readiness with relaxed atomics, so a poll that
follows a wake sees the data only if the protocol orders it. A lost wake is a
deadlock. One control clears the queued flag with a store instead of a swap
and must deadlock. Another keeps a woken clone idle and shows the documented
limit of a shared future.

`Arc` and `Weak` come from std because `Waker` requires them. Loom does not
interleave inside their operations. Preemptions are bounded to two or three.
The cooperative budget and the isolation of panicking wakers are replaced by
plain versions. Loom cannot switch threads during an unwind, so destructors
that run in one are not raced.
