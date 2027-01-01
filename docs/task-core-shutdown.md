# Shutdown obligations for the prototype

**The caller waits for the tasks, not only for the workers.** A thread
outside of the runtime that wakes or aborts a sleeping task holds the only
right to it until it is queued, and all workers can leave meanwhile. Before
decision 0226 `Ok` could come while that future was still there. See (4).

| Link | State |
| --- | --- |
| F1: a task leaves its roll only after it has retired | Proved that the value it needs comes after retirement. Reviewed: its place is that of the same task, and the runtime uses no other way off a roll |
| W1: told only after the last pinned retirement | Exact pinned slab count and exit toll proved. Native thread and slot mapping reviewed and tested |
| Bell: registration cannot miss a ring | Register, withdraw, take all, scan and the final handoff are proved. Lock scope and paying are reviewed and tested |
| E4: Ok means that no movable task is listed | The zero test is proved for the numbers read, not the exact nonzero sum. That workers have left, the locks and the wait are reviewed and tested |
| E4 for a caller on its own worker, or in a destructor of a task that its thread destroys | Exception: Ok means that the other workers have left |
| D visits every worker | Proved for each poll from its cursor. Reviewed and tested: the cursor starts at zero, and each look reads the roll of that worker |
| An expired wait is no completion | Reviewed and tested. The wait does not say which it was, so E4 counts again |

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

## Combined retirement, join, and shutdown

The fixed core's linked shutdown proof checks the reported workers and the
selection for joining (`scripts/shutdown-proof.py`); its close/receipt and
result proofs are separate. Its unbounded external `Runtime::drop` calls
`Thread::join` on the other workers. It did not prove that every retired
value is physically dropped by the runtime or that a bounded shutdown joins
an OS thread whose thread-local destructor fails to return.

`retire-join-links.py` checks the shared-core composition for any finite
sealed workload and one selected retirement, not just a bounded execution
schedule. With fair cleanup, publication, consuming observation (or discard),
worker departure, roll release, and reporting, the selected future is
cleared once and the result cell is consumed once. A retained, fairly polled
join receives the result; abandonment transfers disposal to the unique
runtime right holder. The external successful report cannot precede zero
remaining rolls and zero unannounced workers. With no deadline the worker
join loop additionally waits for the OS threads. A finite deadline can
return `Stuck`, or return `Ok` after logical worker departure but before
thread-local destruction finishes. `Runtime::drop` joins workers but does
not wait for work already held by an outside thread. These are distinct
returns, and the proof does not make shutdown wait for a caller to consume
its join output.

The seam is `Retired` passed by `Running::end` to `Header::finished`.
`task_rights` verifies ownership through `Finish`, `Join`, and `Detach`;
the projection checks the production future clear, result take, and
publication ordering. The runtime's hook returns seats (`room` verifies
reservation conservation) and unlists via the retirement receipt; for a
home worker that physical removal can be deferred. `closing` supplies the
verified `account` call, and `core_delivery::shutdown` supplies the finite
roll/worker drain argument. Native lock/slot identity, the worker exit
snapshot, standard drop/replace and thread join semantics, and fairness
across callbacks and the join poll are composition premises. Neither
`mem::forget`, a permanently blocked or aborting destructor, nor native
alarm/lookout delivery is proved fair here. Transferring a result ends
runtime ownership; disposal by the receiver is outside the theorem.

## Premises and proof boundary

Use Rust mutex exclusion and unlock/lock visibility. Serialize roll operations
per queue, not across workers. R1/E1/E2 use SeqCst fetch-max and authoritative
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

Use executable Verus contracts for the serialized roll decisions, count,
toll, scan and bell map. The current verifier does not supply refinement of the worker loop,
Rust destructor unwinding or OS wake delivery. Separate those obligations
from what the shared functions prove; do not infer API success from D alone.

## Results and remaining checks

[Verus](../crates/ritsu-core-proto/proofs/closing.rs) includes the
[production methods](../crates/ritsu/src/core/closing_steps.rs).
The shared phase decoder and worker decisions distinguish graceful `Refusing`
from immediate `Stopping`. `after_stop` checks the four discriminants and
proves that any observation at or above E1 stops polling and leaves normal
park, regardless of pinned tasks. A worker seeing E1 helps finish refusal
before cancellation. The duty control checks this call order in the source;
it is not a proof of atomic visibility or callback delivery. A worker can
still finish a turn it chose before seeing E1.

The proof supplies the roll field declarations and includes the production
[slab](../crates/ritsu/src/core/slab.rs), including free-list reuse.
Ending implies refusal; once refusing, `left` equals the number of occupied
slots. Each arbitrary update preserves this invariant. The recount handles
holes, and a portion covers a strictly ordered prefix of the remaining live
slots. Insertion requires room in the slab and a representable count. See
[delivery and drainage](core-delivery.md) for the temporal proof from a
sealed roll to zero under fair service and the scope of the adapter checks.

1. **Proved at the roll.** `admit` returns its input unchanged without
   updating a refusing roll for Task, otherwise adds one member. Sweep may
   still enter until `end`, and increments the closed count. Thus either
   lock order with R2 accounts for the race, including removal before R2.
   **Open at spawn:** a roll receives a reference, not the future. This
   proof cannot see early seat/scope rejection, `Spawner::start` dropping
   the unlisted task after unlocking, the pinned list or the task destructor.
   `shutdown` tests the racing spawn, scope return and local tasks.
2. **D: proved scan.** `is_done` requires refusal, pinned absence reported and
   zero occupied slots, and conversely. Refusal and the pinned report persist.
   D starts at zero. `advance` proves that each poll passes only rolls that
   it saw done, stops at the first other one, and returns true only at the
   worker count. The proof uses arbitrary answers for this poll, not a
   simultaneous snapshot. It trusts `Shared::count` to give the fixed length
   and `observed` to read the indexed roll under its lock. By induction
   across polls, even a later Sweep cannot restore user work to the passed
   prefix, given F1 and W1. `closing_links::every_prefix_and_resume` checks
   actual visits for all masks through four rolls, also after an expired
   deadline.

   **F1: proved when the token can be made.** `Running::end` in
   [rights.rs](../crates/ritsu/src/core/task/rights.rs) makes a
   `Retired` and hands it to `Schedule::finished`. Implementations that overrode
   `finished(&self)` must now implement `finished(&self, retired: Retired)`;
   the default still returns an empty `Later`. The
   [rights proof](../crates/ritsu-core-proto/proofs/task_rights.rs) accepts it
   only where the stage holds the output in place of the future, and the
   caller still has the one right to run. The word then becomes DONE, from
   which no run begins. The value has no public constructor and cannot be
   copied, which `rights::only_an_end_retires_a_task_and_only_once` checks
   with programs that must not compile. `Queue::forget`, the only caller of
   `Roll::leave` in the runtime, consumes one. That both have a single place
   is checked in the text by
   `rights::one_place_retires_a_task_and_one_takes_it_off_a_roll`. A slot that `Current::ended`
   holds back is counted too long, never too short.
   **Open:** that the place beside the value is that of the same task. It is
   read from the header in `Header::unlist`, and the verifier sees neither
   the native header nor drop glue. The proof does check the slab slot and
   the allocation named by a receipt given this mapping. For a local task the future is in a
   table of its worker: `Job::poll` clears it when it is ready, otherwise
   `Number::drop` does.
   `runtime::retirement::listed_through_destruction` looks at the roll from
   the last destructor, on completion and cancellation, for both kinds.

   **W1: proved count, reviewed thread mapping.** `Current::unlist_pinned` alone lowers the count of
   pinned tasks and consumes a `Retired`. `may_tell` and the exit loop need
   the count to be zero. Nothing follows, because `start_pinned` runs on the
   same thread after that thread has read a phase that is not open, and one
   thread never sees an atomic go back. **Open,** because the count is a
   `Cell` in a thread-local, and the last step is coherence of a SeqCst and
   a relaxed read. The verifier here models neither. Telling with tasks left
   fails `listed_through_destruction` and `shutdown`. Leaving with tasks left
   fails only
   `shutdown_shuttle::a_worker_waits_for_its_local_task_in_the_hand_of_a_waker`.
   Pinned spawn without its check fails `shutdown`.

   **An expired wait is not a ready poll.** `closing::wait` returns unit on
   either path, so nobody can mistake one for the other. After the grace
   `shutdown_graceful` always goes on to `close` and E4. E4 does not trust
   the end of its own wait either and reads `closing::remaining`. Tests fail
   if `Ok` is returned without E4, if it ignores a stuck worker, or if it
   ignores the tasks that are left.
3. **Proved notification debt.** R2, W1, `end` and successful F1 each
   return a true Toll exactly when the resulting roll is done. An absent
   removal cannot make it done. **Proved for one hold of the bell lock:** for a
   valid map and a number that the caller owns or asks for,
   `Waiting::register` inserts exactly that waker, returns only its
   predecessor, and preserves every other registration, for any number of
   closers. `detach` takes the whole map and keeps the last number, so none
   is given again. Verus treats callbacks as opaque values and trusts the
   standard map contracts. The shared `withdraw` used by `Done::drop` removes
   only its own number. An old waker is discarded after unlocking.

   **Lock scope:** `last_change` checks both orders for the final removal,
   assuming the native critical sections. The lock argument is that if
   the final change precedes D's roll read, D sees completion. Otherwise
   D still holds the bell lock until its waker is installed. F2 or the
   corresponding ring must take that lock to extract the map, so cannot
   slip between check and insertion. Another ring may already have taken
   the waker; it then owes delivery. Alert records an early call under its
   mutex before notifying, so a wake before sleep survives until consumed.
   `closing_links::final_ring_races_replacement_with_another_closer` runs
   Loom on the actual poll and ring with two closers, one replacement and one
   last W1. Giving up the lock between scan and registration fails it.

   **Paying is open.** `closing::refuse`, `Shared::tell_pinned_gone` and both
   transitions in `Shared::retire` ring after unlocking; F1 passes the toll
   through `Home::forget` or `Shared::forgotten`. Rust values can be dropped,
   so `must_use` warns but cannot force the call, and the contract cannot
   either. `shutdown_shuttle` fails if W1, the exit loop or either form of F2
   keeps its toll. No test notices it for R2 and for `end` in E3, and none can:
   whoever waits in D or E4 has refused all rolls before, and in E4 all have
   ended too, so neither can be the change that it waits for. Tests cover neither unbounded histories nor
   progress of wakers and the condvar. `closing_check` exercises the bell with sequences,
   threads, Loom and Shuttle.
4. **E4: proved zero test, reviewed premises.** A runnable can be in the hand of a
   thread that is not a worker of this runtime: one that wakes, aborts or
   drops a handle, a worker of another runtime, or once the limit is over the
   thread that calls the wakers left at the end. The abort by the roll cannot
   make a second one, `Shared::retire` sees empty queues, and the workers
   leave. When the thread goes on, `Shared::distribute` finds every queue
   closed and destroys the future there. By F1 the task is listed until then.

   So after the workers `Runtime::end` waits with the bell of D until every
   roll is done, up to the same deadline. **Reviewed:** a worker that has left
   has ended its roll and told that pinned tasks are gone, so from there on a
   roll is done exactly when it is empty, and F1 owes the ring for the last
   removal. It uses no new step on spawn, wake or poll, and does not spin.
   **Proved:** `closing::remaining` is zero exactly if each number that it
   read is zero, for any count of rolls, and `Roll::left` is the number of
   occupied slots. The rolls are read one after another. An empty one stays
   empty, because `admit` accepts nothing after `end`. A control breaks each
   of these. **Not proved:** that the numbers come from the roll with that
   index under its lock, the note of `Exits::destroy`, that E3 comes before `Exits::leave`, and that a thread
   outside ever goes on.

   `shutdown_shuttle::a_shutdown_waits_for_a_task_in_the_hand_of_a_waker` was
   the test of the fault, and
   `an_expired_grace_waits_for_a_task_in_the_hand_of_a_waker` is the same after
   a grace of zero. The tests in `runtime::retirement` put a runnable into the
   hand of a thread outside, without chance:

   - **It does not go on.** At the deadline `Stuck` has no worker and one
     task. The future is destroyed once the thread goes on, and not polled.
   - **Its destructor wakes or aborts another task** that no worker can take.
     That one is destroyed within, and `Ok` comes after both.
   - **Its destructor ends the runtime.** The task of that destructor is still
     listed and only this thread can end it. `Exits::destroy` notes the
     thread, so `shutdown`, `shutdown_graceful` and Drop wait for the workers
     only. That includes the thread that tells whoever waited for something of
     the runtime, for which E4 waits otherwise. The same exception holds on a worker of the runtime
     (`a_task_can_end_its_own_runtime_without_a_grace`), where tasks can be in
     its queue and its hand.
   - **Drop** waits for workers and ordinarily for notification batches, but not
     for every outside holder of a runnable. A waker that drops the runtime
     directly cannot wait for its own batch (`an_announced_waker_can_drop_the_runtime_directly`).
     A future held by another thread can outlive the runtime.

   **Reviewed only:** an abort reaches `Shared::distribute` by the same
   `Header::schedule` as a wake. If no thread can be started, the last worker
   calls those who waited itself, and clears the roll of a task that this ends.

   A destructor that waits for another thread that shuts the runtime down
   without a limit still waits forever, as on a worker. That is a cycle in the
   program. A local task is safe without E4: its worker waits for the count.
   `shutdown::a_worker_inside_the_destructor_of_a_cancelled_task_is_reported`
   fails if a worker counts as gone too early.
5. **Open.** By inspection `shutdown_background` calls `close` (E1/E2)
   then clears thread handles without E4. The roll proof covers refusal,
   not the ordering of phase publication, unparking, or eventual E3 service.
   `shutdown_shuttle::a_background_end_leaves_nothing` checks eventual
   cleanup on sampled schedules; `shutdown_compat` checks blocking callbacks.

Run `python3 scripts/run-proofs.py --fresh crates/ritsu-core-proto/proofs/closing.rs scripts/closing-proof.py crates/ritsu-core-proto/proofs/task_rights.rs scripts/rights-proof.py`
with Verus configured. The [negative controls](../scripts/closing-proof.py)
break admission, sweep accounting, recount, both drain conditions, waiter
identity, batch transfer, scan coverage, readiness, the sum of E4, work
after the end and three sources of the last wake. [Those of the rights](../scripts/rights-proof.py) also retire a task
too early. Run `cargo +stable test --locked -p ritsu-core-proto --lib retirement`
and `cargo +stable test --locked -p ritsu-core-proto --test rights --test closing_links --test closing_check --test shutdown --test shutdown_compat --test shutdown_shuttle`
for the checks above. Neither test schedules nor these local contracts close
the replacement gate.
