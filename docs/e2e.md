# E1 handoff and cleanup

Run `bash scripts/e2e.sh` and `cargo +stable nextest run --locked -p ritsu --test e2e`.
The [witness](../crates/ritsu/proofs/e2e.rs) is an executable Verus client of
the same generic transition bodies used in the Rust runtime. Its item count
includes imported proofs. Do not sum it with the standalone harness totals.

## Path theorem

For an arbitrary payload type T, one producer supplies Some(value) or abandons
the channel (None). A child forwards the receive result unchanged. The witness
checks the parent observes that exact result even if cancellation is requested
during the completing poll. A second resolution from sender destruction cannot
replace it. The parent replaces its observer before completion and consumes
the committed result. Terminal wake attempts cannot schedule a new poll.

The theorem quantifies over four representative serialized schedules. Publish
before registration, after registration before inspection, after an empty
check before Pending, or after parking. In both pending cases one ticket is
owed, a duplicate wake creates none, and the next poll consumes the result.
The withdrawal theorem covers queued abort, idle abort, deferred cancellation,
shutdown of an idle owner and retirement during poll unwind before publication
of a join result. It establishes a cancelled join and terminal wake exclusion.
The missing-registration mutant must fail the delivery precondition.
A second control deletes pending restoration in a private copy of the actual
runtime step. It must fail the finish_pending postcondition. A syntax or
dependency error fails the check.

## Queue and owner lease

The [production executor](../crates/ritsu/src/executor.rs) and this witness
expand the same [dispatch bodies](../crates/ritsu/src/dispatch_steps.rs).
Verus checks generic Rust VecDeque, Option and Vec operations against vstd
collection contracts. For arbitrary element types, enqueue appends the exact
signal. A ready root preserves the entire queue. A task turn removes exactly
the front and preserves the suffix. Identity rejection leaves a job untouched.
A matched dispatch takes the job, leaving an empty slot. A returning pending
poll restores the job unless cancellation requires disposal. In that case
the caller receives the job for destruction outside the registry borrow.
Lease release appends an index to the free vector only for a vacant slot.

The composed trace projects one generation to an index-zero token. It starts
with an empty deque and free list, exercises root priority, and follows the
actual dequeue and lease steps across poll, wake and cancellation. Successful
completion, abort and modeled panic leave no queued signal and exactly one
returned index. Shutdown destroys the idle registry without recycling.
Tests also exercise a nested tick during a cancelled destructor and growth
by 128 tasks while the first job has an outstanding lease.

## Transition ledger

| Edge | Checked code or theorem | Remaining assumption |
| --- | --- | --- |
| Publication to take | [Generic slot](../crates/verus-memory/src/transitions.rs) through the publication harness | Endpoint wiring, lock synchronization and correct choice of slot |
| Register, claim and deliver | [Observer transfers](../crates/verus-async/src/waiter.rs) called by [one-shot](../crates/ritsu/src/channel/oneshot.rs) and the witness | Exclusive access, identifier stands for a live waker, callbacks run outside guards |
| Wake, turn and Begin | [Machine](../crates/verus-async/src/machine.rs), [turn](../crates/ritsu/src/turn.rs), enqueue_task, next_turn and lease | Mutex serialization, queue selection, parking and eventual publication |
| Slot to job and back | take_job, finish_pending, release_index and return_pending | Arc pointer identity, index bounds, exclusive reservation during reentry, invocation of Drop and the collection contracts |
| Return and consume | [Join operations](../crates/verus-async/src/join.rs) under the rights harness | The caller supplies the actual receive result and invokes callbacks correctly |
| Abort, panic and shutdown | Shared retire, withdrawal and [owner cleanup](join.md) | Owner withdrawal, unwinding, destructor order, external effects and final deallocation |

The [integration tests](../crates/ritsu/tests/e2e.rs) exercise actual Rust
threads, pending polls and reference counts. They also check withdrawal after
a remote send and panic after taking a payload. The Verus client is a finite
composition proof. It does not quantify over all runtime interleavings or
prove the production executor refines this schedule. Its parent observations
are normalized around the result transfer and do not model reentrant
callbacks. The [separate temporal theorem](temporal.md) requires explicit
fairness. No liveness follows merely from the executable witness.

## Second client with bounded delivery and cancellation

`admitted_delivery` composes two executable checks for any byte. A single
permit passes to
a waiting child, optionally through a cancelled grant. The child returns
the permit before the one-shot witness forwards the byte to the parent.
The integration test `selected_permit_withdrawal_then_mailbox_to_parent`
exercises this trace with a remote sender and a real mailbox.

The [mailbox proof](mailbox.md) covers the queue in between separately. Mutex
serialization, ticket removal in the waiter map and waker invocation
remain assumptions. The composition covers one serialized delivery,
not arbitrary interleavings, weak memory or total correctness.

## Finite cooperative service

The shared [budget](../crates/verus-async/src/budget.rs) charges each
checkpoint. The owner restores a 64-unit thread-local quota at every
poll and restores its caller's context on unwind. Exhaustion self-wakes
and returns Pending before the operation. A CPU loop without checkpoints
is unrestricted. Native channel send and receive, Linux readiness, buffer
acquisition, bounded reading and JoinSet observation cooperate.

The [client](../crates/ritsu/proofs/e2e.rs) finite_service composes
the executable charge, wake coalescing, queue pop, owner slot take and
restore, terminal release and typed one-shot delivery. For any finite
work count and positive quota, it returns the original value on completion
or closes the reply on cancellation at an exhausted checkpoint. Both
paths return exactly one free index. The lexicographic measure decreases
on each unit of work or on service of an exhausted poll. This witness
explicitly runs the next lease. It assumes service, serialized transitions
and one generation. It does not prove arbitrary executor traces, wake
delivery, physical allocation release or OS fairness. The separate TLA
FIFO and permit models reason about conditional service.

Remote submission now stores the input future inline in the pinned
submission. A generational [JoinSet](join-set.md) probes queued keys and removes
the selected key only after observing Ready. Dropping a pending join_next
retains the task. A split abort handle retains only a weak reference.
These paths have [runtime tests](../crates/ritsu/tests/cooperative.rs).
Remote submission keeps separate scheduling and join state.

## Shared publication storage

The synchronous memory slot accepts an optional observer. Ritsu stores
an AtomicWaker in the same Arc and removes its second allocation. The
publisher releases the slot lock before calling the observer, including
on abandonment. The receiver registers before checking and unregisters
on terminal observation or drop.

The observer_race client verifies typed payload and registration ownership
for two orders after resolution. Either the publisher claims the new waker
or receiver cleanup removes it. The old waker returns at replacement.
Loom compiles the actual memory wrapper with its lock and races take against
publication or abandonment. The Verus client assumes lock cuts and normal
callbacks. It does not prove Arc internals or notification delivery.

The release perf binary publication instruments the system allocator
around channel construction, publication and receiver drop. With inline
payloads of 0, 8 and 4,096 bytes the [original](../perf/publication-before.csv)
two allocations took 64, 72 and 4,160 bytes respectively. The
[combined](../perf/publication.csv) allocation took 48, 56 and 4,144.
The CI check requires exactly one allocation and a matching free. Runtime
setup, job storage, registration and payload-owned allocations are excluded.

## Interference during remote cleanup

The [remote witness](../crates/verus-async/proofs/remote.rs) uses the
production transfer and release arithmetic, registration, cancellation,
withdrawal, finish and observation. It allows the original worker to
refill immediately and a destination peer to finish before the stolen
task. Early cancellation prevents polling. A later abort can lose to an
in-flight Ready. A withdrawn result is returned for disposal rather than
published. The client checks destination capacity and the rescan decision.
It assumes serialized inbox transactions,
normal callbacks, matching destructor order and accurate Arc lifetimes.

The memory one-shot proofs above apply to standalone channels. Remote
submission uses the [paired worker
control](runtime.md). Loom runs [the shared operations](../crates/ritsu/loom/tests/remote.rs)
with competing disarm, replacement, withdrawal and completion. These
bounded checks do not prove arbitrary interleavings, the relation between
all peer slots or progress of blocked workers. Run the remote and E2E
proof files independently.

## Allocation retirement after a steal

The [control witness](../crates/ritsu/proofs/control.rs) tracks one control
allocation of a remote task. The pointer permission stands for the shared
allocation, and a marker tracks the payload lifetime independently of it.

The allocation starts with worker and observer strong rights and one
implicit weak right plus any finite number of external cancellation
rights below counter overflow. A representative upgrade either obtains
a temporary strong right or loses a stale CAS after the two releases.
Payload retirement precedes destruction of the control header. External
rights can keep storage alive but cannot upgrade from zero. The final weak
release consumes the linear vstd pointer permission and frees the cell.
`retire_observer` adds the optional relay of a compact cancellation right.
The proof serializes the count effects of the worker and observer after
both rights have been accounted for. It reuses verus-memory's checked
reference-count decisions with SC vstd atomics. Standard Arc internals,
its weaker orderings, arbitrary overlapping upgrades, actual destructor
code and OS scheduling remain trusted or unmodeled.

## Cancellation after publication

The [sticky cancellation temporal proof](../crates/verus-async/temporal/cancellation.rs)
starts after the winning swap. A subscriber may still hold the listener
lock after reading the old flag. Its insertion completes before the winner
can detach the map. Duplicate swaps cannot detach another batch.
While the listener remains interested, detachment and each earlier
callback reduce a finite rank. The selected callback makes the listener
eligible for a final repoll. A spurious repoll can finish earlier.

The argument assumes the registering thread eventually releases its
guard, the winner obtains that guard and dispatches callbacks, callbacks
return or unwind to the handler, and the notified parent is eventually
repolled. It abstracts the detached ordered iterator by repeated minimum
extraction. Physical observer permissions survive an early repoll at the
last representable ticket. A blocked-callback test checks the corresponding
Rust ordering. Loom checks the weaker publication orderings separately.
Replacing predecessor removal with a stutter fails both the temporal
rank step and the executable map refinement.

## Worker registration across pending polls

An owner with a matching stored worker waker keeps it without
cloning on every poll. A closed worker skips the poll without cloning.
Only private Arc-backed scheduler wakers pass through this check.
Cloning an arbitrary parent waker still takes place outside the lock.
The [replacement witness](../crates/ritsu/proofs/output.rs) `replace_route`
permits false negatives from `will_wake` and covers the closed worker.
