# Shutdown obligations for the prototype

Use the [step names](task-core-prototype.md#shutdown). A submission means one
user future, not an internal Sweep. Retirement means the task can no longer
be polled and its future has been destroyed; a retained result or stale wake
handle need not have been reclaimed.

1. **Admission (safety).** A submission racing close is refused and its
   future returned or destroyed once, or accepted and counted until retirement,
   never both or neither. The decision for movable work is insertion on the
   home roll under the same lock as R2, not the earlier phase or seat check.
   Different rolls may refuse at different instants. Before R2 the list itself
   is the count. Pinned work instead belongs to the owner's live set until W1.
2. **Grace (safety).** `shutdown_graceful` can return `Ok` only after every
   accepted task has retired. D becoming ready must imply no user work left,
   even though it scans rolls separately. Expiry is not readiness: after a
   timeout this claim needs E3 and E4 too. Success does not imply normal completion.
3. **Last wake.** A closer still waiting on an unfinished roll cannot miss
   its last wake. The transition to done owes a ring and either D observes
   completion or registration precedes delivery (safety). If the condition
   stays true the waiter eventually rechecks or reaches its deadline
   (conditional liveness). This includes concurrent closers.
4. **Cancellation (safety).** After successful cancelling shutdown no accepted
   task continues running and each accepted future has been destroyed exactly
   once. Check the literal claim also for a caller on its own worker: E4
   explicitly excludes that worker. `Stuck` is not success.
5. **Background.** On return admission is closed and cancellation requested
   (safety), not necessarily observed. No drain or join is promised. Eventual
   worker cleanup is conditional liveness, not a bound on return or cleanup.

## Premises and proof boundary

Use Rust mutex exclusion and unlock/lock visibility. Serialize roll operations
per queue, not across workers. R1/E2 use SeqCst fetch-max and authoritative
phase reads are SeqCst; a relaxed hint need not see closure. Do not treat
publication, callbacks or the entire close as atomic. The bell mutex spans
D's check and registration; taking the waker map uses that same mutex.
Alert uses its own mutex and atomic release-and-wait with predicate recheck.
Assume valid slot ownership, no exhaustion of slots, waiter IDs or counters,
successful allocation, no process abort or internal panic, and standard Rust
ownership, lock, waker and condition-variable contracts. Only progress needs
fair scheduling, eventual lock acquisition and delivery, returning polls,
destructors and callbacks, and advancing clocks for finite waits. Grace alone
cannot make a pending future ready. Pinned spawn uses a relaxed phase read on
its owner; the argument after W1 needs same-thread coherence following the
owner's observation of refusal, not prompt propagation of R1.

Target executable Verus contracts for the serialized roll decisions, count
and toll. The current verifier does not supply refinement of the worker loop,
Rust destructor unwinding or OS wake delivery. Separate those obligations
from what the shared functions prove; do not infer API success from D alone.

## Results and remaining checks

[Verus](../crates/ritsu-core-proto/proofs/closing.rs) includes the
[production methods](../crates/ritsu-core-proto/src/closing_steps.rs).
The proof supplies the field declarations and a slab adapter. It checks a
single arbitrary step from a valid roll, not a bounded history. Initially
`ending` and `refusing` are false. Ending implies refusing; once refusing,
`left` equals the number of occupied slots. Each update preserves this
invariant. The recount loop counts the occupied prefix for arbitrary holes.
Assume `places` and `get` report the slot extent and occupancy, an insert
adds precisely the supplied member, and removal removes only the named live
member if present. The adapter uses append and pop as witnesses for count
changes, not as implementations of free-list reuse. Insertions require both
extent and occupancy below `u32::MAX`. Slot identity, reuse and the actual
`Slab` implementation are not verified here.

1. **Proved at the roll.** `admit` returns its input unchanged without
   updating a refusing roll for Task, otherwise adds one member. Sweep may
   still enter until `end`, and increments the closed count. Thus either
   lock order with R2 accounts for the race, including removal before R2.
   **Open at spawn:** a roll receives a reference, not the future. This
   proof cannot see early seat/scope rejection, `Spawner::start` dropping
   the unlisted task after unlocking, the pinned list or the task destructor.
   `shutdown` tests the racing spawn, scope return and local tasks.
2. **Proved per observation.** `is_done` requires refusal, pinned absence
   reported and zero occupied slots, and conversely. Refusal and the pinned
   report persist. Thus even if a later Sweep makes the predicate false,
   the prefix D passed cannot regain user work, provided W1 is truthful.
   **Open at return:** F1 must remove only retired tasks, W1 must follow
   the last pinned retirement, and D must visit every worker. None follows
   from the roll's inputs. On timeout `closing::wait` returns the same unit
   value as on readiness; `finish` checks worker exits, not the rolls.
   Relating those exits to retirement needs the E3 proof in (4).
   `shutdown` checks grace expiry and stuck workers; `shutdown_shuttle`
   checks accepted work and concurrent shutdown.
3. **Proved notification debt.** R2, W1, `end` and successful F1 each
   return a true Toll exactly when the resulting roll is done. An absent
   removal cannot make it done. **Lock argument, not a Verus proof:** if
   the final change precedes D's roll read, D sees completion. Otherwise
   D still holds the bell lock until its waker is installed. F2 or the
   corresponding ring must take that lock to extract the map, so cannot
   slip between check and insertion. Another ring may already have taken
   the waker; it then owes delivery. Alert records an early call under its
   mutex before notifying, so a wake before sleep survives until consumed.
   The roll contract cannot enforce paying a Toll, map replacement/drop,
   wake execution or condvar progress. `closing_check` exercises the bell
   with sequences, threads, Loom and Shuttle; `shutdown_shuttle` covers two
   closers and a worker going to sleep.
4. **False as universal, open off-worker.** `finish` excludes the caller's
   worker. In `shutdown::a_task_can_end_its_own_runtime_without_a_grace`
   the calling future continues past `shutdown(...).unwrap()` by design.
   This is not a new runtime defect. Off-worker success needs a refinement
   from aborting roll portions, dropping queued bodies and finishing active
   polls to each worker's `Exits::leave`, including ownership during moves.
   A count cannot prove uniqueness of destruction. `shutdown` checks live
   payloads and cancellation behind a stuck poll; `shutdown_compat` checks
   blocked wakers and the graceful self-call panic.
5. **Open.** By inspection `shutdown_background` calls `close` (E1/E2)
   then clears thread handles without E4. The roll proof covers refusal,
   not the ordering of phase publication, unparking, or eventual E3 service.
   `shutdown_shuttle::a_background_end_leaves_nothing` checks eventual
   cleanup on sampled schedules; `shutdown_compat` checks blocking callbacks.

Run `python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/closing.rs scripts/closing-proof.py`
with Verus configured. The [negative controls](../scripts/closing-proof.py)
break admission, sweep accounting, recount, both drain conditions and three
sources of the last wake. Run `cargo +stable test --locked -p ritsu-core-proto --test closing_check --test shutdown --test shutdown_compat --test shutdown_shuttle`
for the checks above. Neither test schedules nor these local contracts close
the replacement gate.
