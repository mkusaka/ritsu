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
The missing-registration mutant must fail the delivery precondition. A syntax
or dependency error fails the check.

## Transition ledger

| Edge | Checked code or theorem | Remaining assumption |
| --- | --- | --- |
| Publication to take | [Generic slot](../crates/verus-memory/src/transitions.rs) through the publication harness | Endpoint wiring, lock synchronization and correct choice of slot |
| Register, claim and deliver | [Observer transfers](../crates/verus-async/src/waiter.rs) called by [one-shot](../crates/ritsu/src/oneshot.rs) and the witness | Exclusive access, identifier stands for a live waker, callbacks run outside guards |
| Wake, turn and Begin | [Machine](../crates/verus-async/src/machine.rs), [turn](../crates/ritsu/src/turn.rs), path and begin | A ticket bit represents the one entry. The physical deque, mutex, parking and registry identity must implement it |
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
