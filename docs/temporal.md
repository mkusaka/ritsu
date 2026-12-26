# Task rights and FIFO progress

Run from the repository root with the pinned Verus toolchain active.

```bash
bash scripts/check.sh proofs
bash scripts/temporal.sh --negative-only
bash scripts/temporal.sh
```

The regular proof suite includes [task rights](../crates/verus-async/proofs/rights.rs).
The negative control verifies the original lifecycle, then edits a temporary
copy so a wake during a poll leaves the task running without recording a
notification. The check requires a postcondition failure in
`wake_during_poll`. A compiler failure alone cannot pass this check.

The full temporal script also downloads [verus-tla](https://github.com/anvil-verifier/verus-tla/tree/ff97d67bd2dd1e3f277dbf182d4c907aa7b0eee8),
checks the pinned SHA-256 digest, caches the archive under `.tools`, verifies
and builds the library, and imports its proof metadata. This optional path
keeps the Cargo workspace and regular proofs independent of the download.
The proof relies on Verus, vstd, and the imported library's trusted definitions
and axioms.

## Per-task safety

The model uses the same transition table as the runtime. It starts with one
enqueue obligation. Publishing and popping move the obligation into the queue
and then to a worker. Only a claimed queued task can enter a poll. Cancellation
of a queued task preserves its ticket for cleanup, even between pop and begin.
Cancellation of an idle task creates a cleanup ticket. The invariant bounds
the sum of outstanding, queued, claimed, polling, cleanup and destroyed counts
by one. It also permits a join result to be consumed before the completing
poll returns and bounds both resolution and consumption by one.

These are mathematical counters over serialized actions. Refinement from
concrete atomics, queue storage and ownership to these actions remains open.
The proof does not cover panic, detached handles or shutdown.

## Conditional progress

[The FIFO theorem](../crates/verus-async/temporal/fifo.rs) models a single
queue using unbounded head and tail ticket numbers. Each step stutters,
appends one ticket, or pops the oldest ticket. Assuming weak fairness of
pop, every waiting ticket with finitely many predecessors eventually leaves
the queue. Appending cannot increase a ticket's rank. The proof uses
`wf1` to decrease the rank at each pop and `leads_to_trans` to combine
those steps. No fairness assumption targets an individual ticket.

A worker must keep servicing a continuously nonempty queue for the fairness
assumption to hold. A blocking poll can violate that assumption. The theorem
starts after enqueue and ends at dequeue, which may lead to cleanup. It
does not establish eventual publication, future completion, a latency bound
or fairness for a work-stealing scheduler.

## Executable transition check

[The executable harness](../crates/verus-async/proofs/executable.rs) checks
the shared bodies of the Rust const functions `step` and `apply` in Verus
executable mode. For every state and event, `apply` preserves the modeled
transition and requests publication exactly for an idle wake, idle cancellation
or a pending return after notification.

The rights proof checks the same decision in specification mode. In
`apply_refines_dispatch`, each requested insertion discharges one new enqueue
obligation and increments the modeled queue count once. Starting a poll consumes
one claim. In `cancel_after_claim`, cancellation after a pop leaves the claim
with the worker. A stale begin cannot start a poll and the claim can move to
cleanup without a second insertion.

This assumes equivalent macro expansions, a live queue and execution of each
requested insertion once. The proof covers the decision and modeled accounting.
It does not check the weak reference upgrade, mutex, physical queue mutation
or compiled binary.
