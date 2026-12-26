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
| Register, claim and deliver | [Observer transfers](../crates/verus-async/src/waiter.rs) called by [one-shot](../crates/ritsu/src/oneshot.rs) and the witness | Exclusive access, identifier stands for a live waker, callbacks run outside guards |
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

`admitted_delivery` composes three executable checks for any byte. The
shared FIFO steps accept it in an empty queue, close admission, drain
the same byte and establish empty closure. A single permit passes to
a waiting child, optionally through a cancelled grant. The child returns
the permit before the one-shot witness forwards the byte to the parent.
The integration test `selected_permit_withdrawal_then_mailbox_to_parent`
exercises this trace with a remote sender and a real mailbox.

The FIFO proof abstracts the mailbox payload by its byte value. In Rust
the ticket indexes a separate array. The slot correspondence, mutex
serialization, ticket removal in the waiter map and waker invocation
remain assumptions. The composition covers one serialized delivery,
not arbitrary interleavings, weak memory or total correctness.
