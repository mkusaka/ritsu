# Waiting for spawn capacity

`spawn_wait` waits for a chance to submit, not for the child to finish.
`spawn_on_wait` restricts that chance to one worker. Neither reserves a slot.
FIFO describes waker selection **within one queue**, not admission order.

## Entry and retry

[The admission loop](../crates/ritsu/src/runtime.rs) checks the cooperative
budget, then tries once without a ticket. Only `Full` starts a wait.
Before each retry the caller registers its current waker. Another `Full`
leaves the original unstarted future in the pending operation. Dropping it
drops that future. A terminal rejection returns the future in
[SpawnError](../crates/ritsu/src/runtime/spawn_error.rs). Acceptance
transfers it to the runtime.

A release offers one slot to the runtime queue and the affected worker's
queue. The two callbacks can race each other and new submissions. A retry
uses the original ticket. An older waiter that keeps losing the slot can
wait indefinitely. A task waiting for a child while holding the last slot
can prevent the very release it needs.

## Latest observer at release

The [queue](../crates/ritsu/src/runtime/vacancy.rs) stores one waker per
parked ticket. Selection removes the smallest key and calls its waker
outside the lock. A refresh cannot recall a callback already taken. Dropping
a parked ticket removes it. Dropping a ticket after selection asks the queue
to wake the oldest waiter now present. If a wake panics, the release tries
later keys only up to the ticket limit it observed at selection.
[Observer evidence](record/vacancy-proof.md#latest-observer-at-release).

## Why a release cannot simply miss a waiter

The waiter publishes its registration, fences, then scans. The releaser
publishes capacity, fences, then reads the waiter count. The
[no-double-miss argument](../crates/ritsu/proofs/vacancy.rs) needs coherent
histories and the ordering of both sequentially consistent fences. The
[weak-memory proof](../crates/verus-memory/irc11/vacancy_hint.rs) takes the
fence constraints as premises. It does not establish them for Rust.
[Bounded Loom tests](../crates/ritsu/loom/tests/vacancy.rs) use the queue
with substituted synchronization types. Neither result makes a slot stay
free until a particular task runs.

## Whole shutdown cohort

Closing admission detaches the parked map and attempts each callback. A
later registration must still retry and observe refusal. A callback that
blocks can delay the rest. Even [timed shutdown](../crates/ritsu/src/runtime/shutdown.rs)
can call wakers on the caller if the helper thread cannot start.
[Snapshot evidence](record/vacancy-proof.md#whole-shutdown-cohort).

[Temporal progress](../crates/verus-async/temporal/vacancy.rs) for a finite
batch or cancellation chain requires fair service. A useful wake also needs
a working executor and a task that repolls or drops the waiter. Assume
terminating callbacks, correct mutex and map operations, and no exhaustion
of the [u64 ticket counter](../crates/ritsu/src/runtime/vacancy_ticket.rs).

## Verification tooling

[The proof generator](../scripts/vacancy-proof.py) combines selected runtime
steps with proof clients. The following entries describe the scope of each
argument. A trace for one job or two workers is not a proof of every
interleaving of shutdown, user destructors and the scheduler.

### Induction over locked workers

[Inbox contents and capacity accounting](record/vacancy-proof.md#induction-over-locked-workers).

### Indexed worker counter replay

[Counter histories for multiple workers](record/vacancy-proof.md#indexed-worker-counter-replay).

### From linked queue progress to a worker claim

[Conditions for a claim](record/vacancy-proof.md#from-linked-queue-progress-to-a-worker-claim).

### Panic payload delivery during capacity refill

[Result ownership and refill](record/vacancy-proof.md#panic-payload-delivery-during-capacity-refill).

### Physical slots at shutdown

[Detached slots and retirement](record/vacancy-proof.md#physical-slots-at-shutdown).

### Unpolled shutdown settlement

[Cancellation before the first poll](record/vacancy-proof.md#unpolled-shutdown-settlement).

### A constructive shutdown trace

[One job from an empty fleet](record/vacancy-proof.md#a-constructive-shutdown-trace).

### Group withdrawal on two workers

[Two-worker case](record/vacancy-proof.md#group-withdrawal-on-two-workers).

### Abandoning a partially collected group

[Withdrawal after partial collection](record/vacancy-proof.md#abandoning-a-partially-collected-group).

[Full verification record](record/vacancy-proof.md), including negative
checks, assumptions and the boundaries between proof clients.
