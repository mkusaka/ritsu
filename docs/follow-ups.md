# Follow-up notes

## Correctness and evidence

- [The combined alternating TLS echo](https://github.com/mkusaka/ritsu/actions/runs/52022365002/job/160849875488)
  timed out after 120 seconds on `3a41ef8a`. Keep the two transport
  cases separate and keep the 20 ms direction deadlines. If it recurs,
  sample both transfer cursors and the pending transport owner. The
  isolated repetitions on `068c4446` do not identify the cause.

- Connect the verified join, retirement and turn operations to physical queue storage, poll leases and shutdown. Check destructor ordering, observer callbacks and detached results under unwinding.
- Discharge the temporal proof’s delivery, publication and service assumptions for a concrete worker. Account for wake coalescing, cancellation and lock contention.
- Keep the mutex publication path until an optimized implementation establishes the iRC11 premises, lifetime and reclamation for real allocations. Audit the experimental verifier before making it a release gate.
- Connect the io_uring gate to actual buffer lifetimes and driver teardown. Investigate kernel cancellation and fatal driver errors before expanding beyond positional file I/O.
- Poll panics in remote jobs become cancellation. A distinct panic result is the first [current priority](plan.md#current-priorities). Include a policy for panicking destructors. A blocking poll still delays shutdown. Groups own static futures. Borrowing scopes would need a separate lifetime argument.

## Performance and usability

- The storage probe shows cold batches, large values and retained wakers still allocate about three times per task. Local reuse retains up to 256 empty pairs. Consider a single-allocation cold path only with a pinning and lifetime argument.
- Repeat p99.9 measurements on an isolated host. Collect CPU migrations and allocator overhead. Compare open-loop arrivals with the closed-loop remote wake probe.
- Test targeted notifications on multiple bitmap words under skew, including starvation of high indices. Require a park protocol and ordering proof before experimenting with a lock-free ready queue. Keep started tasks on their owner.
- Extend CI to other operating systems. Cache pinned tools and isolate the optional iRC11 build. The explicit Actions checkout ref can move between dispatch and checkout.
- Review public error types, cooperative budgets, timer overflow behavior and documentation before publication. The crates remain unpublished.

## After M5

- Keep compact opt-in. Measure overlapping pending signals and retained
  registry capacity before promotion. Evaluate storage overlap for large
  futures and results without weakening pin guarantees.
- Extend the one-generation ticket witness to all histories and prove
  preservation of the distinct-peer invariant. Test delayed publication across park and reuse.
  The mailbox still locks values and broadcasts to all waiting senders.
- Relate two-worker cleanup to actual group drop and terminal releases.
  Prove the native wait queue implementation and the mapping from byte
  tickets to payloads. Keep synchronization and destructor assumptions visible.
- Repeat the paced workload for hours on native Linux. Track allocator
  retention after the observed RSS increase and exercise driver loss.

## Post-integration backlog

- Separate compatibility aliases for old lock guards and channel errors
  from the native API. Document cancellation when adapting third-party traits.
- Investigate sequential abort latency in JoinSet. The ready FIFO reduces
  dormant repolls but cancellation still crosses the worker boundary.
- Compare explicit yields and automatic charging on I/O.
- Measure timer registration churn, pool checkout and Unix tail latency
  on isolated cores. Compare queue high-water bytes as well as throughput.
- Measure delayed publication and stalled
  writers using the new recovery details. Never resubmit an ambiguous write by default.
- Keep protocol work gated on bounded cancellation-safe stream contracts.
  Preserve over-read bytes through parser handoff and test partial writes.

## Integration follow-ups

- Benchmark VersionedEvent with many independent cursors and slow readers.
- Separate retained control bytes from live output bytes when measuring weak
  abort handles. Record escaped signal counts in ticket reuse measurements.
- Preserve the full-inbox rejection allocation gate during any admission
  redesign. A pending-credit counter alone does not make stealing lock-free.
- Measure recovery latency under concurrent failures and quota exhaustion.
  Track missing CQEs separately from delayed completions and setup denial.

- Keep inline readiness opt-in. Repeat [paired loopback](io.md) with
  isolated CPUs, record syscall retries and compare context switches
  before promotion. Evaluate the one-CPU gap against smol separately.
- Extend the serial cursor witness to concurrent positional requests and
  independent descriptor clones. Keep filesystem offset semantics external.
- Repeat deadline refresh and cancellation cost on isolated hosts after
  idle join support. Separate lock and B-tree lookup time from scheduling.
- Decide whether to retire the former macOS poll driver. It is now a test
  fixture for poll_owner, poll_failure and their Loom client. Then share the
  retry loop that the epoll and kqueue drivers currently duplicate.

## Concurrent integration checks

- On a budget-deferred re-poll, refresh or retire a previous observer
  before yielding to the new one. Replays on a candidate that skipped
  this step exposed stale wakes in nine seeded models. Examples include
  actor_replies (4573217210587323162, 126 steps) and oneshot_model
  (14333917862663711414, 34 steps). Refund only the reservation of a
  pending attempt so a prefix of blocked children cannot starve a ready
  sibling. Preserve any charge incurred by a reentrant callback.
- AtomicWaker's Observer adapter currently calls wake directly on
  publication and abandonment. Both can propagate a hostile callback
  despite the Observer return contract. Two isolated regressions fail.
  Dispatch the extracted observer through the existing guarded helper
  and keep direct user calls to AtomicWaker::wake unchanged.
- In the one-shot receiver at `487d156b`, `is_ready()` unlocks before
  `poll_unmetered()` locks again. With an exhausted budget an empty
  first read bypasses the yield, then a concurrent send or sender drop
  can make the second read consume a terminal state. Decide readiness
  and either register or defer under one lock on the exhausted path.
  Dispatch the self-wake only after unlocking. Retain the virtual clock's
  explicit unmetered entry point. Check both outcomes by pausing a sender
  between the two reads before replacing them.

- While the channel and sync landing is in progress, retain the pending
  observer retirement fixes. Nine refresh sites in channel.rs, rendezvous,
  pipe, groups, locks and initialization need guarded waker destruction
  during unwind. Recheck all nine against the landed code. Keep payload
  drops separate from callback retirement.
