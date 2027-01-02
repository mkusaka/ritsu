# Listener handoff: three schedules

Keep `serve` on the caller. A connection's join key is not its permit.
At [d6501f71](https://github.com/mkusaka/ritsu/blob/d6501f71/crates/ritsu-http/src/serve.rs)
`admit` charges global and canonical address seats; the release runs only
after **both** registration and task keep are gone. Upgraded sockets and
split halves can outlive a handler. Never refund on join, refuse after setup,
or move a callback under the seats lock. Keep the same stop-first races,
error backoff, connection IDs, handler cut and absolute cleanup deadline.

1. **C: reap in bounded batches.** `ReadySet::insert` queues the key;
   `now(join_next)` can allocate a completion waker before the first poll
   ends. Dropping `Next` already unregisters the supervisor. Delay that
   first probe until 32 retained keys or the configured limit, whichever
   is smaller. Keep eager joining on shutdown. A long-lived first child
   must not hide later completions; use the ready set, never FIFO joins.
   A final partial batch plus zero grace can misreport completed peers:
   harvest already-ready keys before computing forced counts. Never wait
   for the next batch to return a socket seat.
2. **B: movable accept pump.** Keep shutdown, grace, abort, handler book and
   drain on the caller. Lend only acceptance, admission, spawn and normal
   reap to a movable task. Stop must reclaim the listener and join state
   before drain, even if the pump is asleep; no unbounded channel or extra
   charged slot (capacity one would deadlock). Test a queued pump behind a
   blocked handler with one free peer, including a no-help plant. A running
   poll cannot migrate. If both workers block, or the only worker blocks,
   waiting for the pump's next poll loses the cleanup bound. A caller must
   be able to take the idle state back without polling a blocked worker.
3. **A: caller owns worker N.** Start N−1 threads and lend the last role to
   one outer `block_on`, polling its non-`Send` root pinned on that thread.
   Nested, concurrent and foreign-runtime callers must use independent
   signals, never borrow a busy role or poll another root. With N=1, work
   submitted before entry or after return stalls without a standby worker.
   Normal return and unwind must invalidate the root, transfer queued work,
   driver and alarm ownership and restore prior TLS before releasing the
   role. A pinned child or blocking root can prevent transfer. `spawn_blocking`
   still needs its separate bounded pool; a synchronous wait for reentry
   can deadlock. Do not prototype without a worker-lifetime protocol.

Tokio 1.55.0 `runtime/park.rs` parks the outer caller separately; its Hyper
fixture lacks this supervision. Compare it, do not assume substitutability.
See [limits and measurements](supervisor-handoff.md).
