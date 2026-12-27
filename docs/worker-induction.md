# Worker ownership under interleaving

## Verification decision

An inductive safety claim is feasible for the fixed-placement and locked
stealing workers. The existing Verus inbox lemmas describe each admitted
identity, and the shared local state transitions account for ticket,
poll and destruction rights. Quantifying over a map of workers and one
record per job avoids fixing a particular pair or order of actions.
The proof can check the exact serialized state changes after successful
admission, claim, transfer, cancellation, polling and shutdown.

At every cut a held reservation belongs to exactly one inbox. Unclaimed
jobs are queued at their home worker. A local claim or steal installs
one owner and consumes that queue entry. The owner is fixed from then
on. Cancel requests can race queued, claimed and running work. A closed
worker cannot accept new reservations. Destruction invalidates all poll
rights and releases the reservation. Consumed identities cannot reenter
the system. Pending returns are counted at logical release, before the
next protected capacity check.

The assumptions are linearization by the existing ordered mutex pair,
identity-preserving queue removal, generation freshness, exclusive owner
callbacks and Rust destruction semantics. Progress requires returning
polls, destructor completion and fair worker and wake service. An atomic
lane has separate reservation and publication points. Its intermediate
states require a different refinement.

## Checked obligations

[The fleet proof](../crates/verus-async/proofs/fleet.rs) checks an empty
fleet, preservation for an enabled step and induction over every prefix
of a finite enabled trace. Each action gives its own preconditions.
A close changes one worker. A transfer changes two inboxes and one record.
All other jobs must remain associated with the right queues. Unsuccessful
attempts and unrelated program steps can be omitted from this projection.

`move_credit` calls the production `transfer_live` and checks both physical
counts against the updated worker map. `abort` calls `disarm` and returns
the displaced registration. `no_reuse` rules out duplicate admissions
and repeated release, preserves the owner of a started job, and makes
destruction, publication and consumption monotone. A request suppresses
a later user Begin. A poll already authorized can finish. Local steps
use the existing task rights proof, including a separate retirement
transition during shutdown. No new runtime transitions or proof axioms
are needed.

The theorem assumes that physical operations refine the stated actions.
It covers all interleavings of those actions. It does not prove every
Rust instruction implements an action or give a liveness guarantee.

```sh
.tools/verus-x86-linux/verus crates/verus-async/proofs/fleet.rs
.tools/verus-x86-linux/verus crates/verus-async/proofs/fleet.rs --verify-only-module execution --verify-function preserve --cfg forget_thief_control
```

The second invocation must reject a transfer that leaves the source
in the job record. It fails when checking queue and owner agreement.

## Atomic lanes verification decision

The single-lane partition and checked CAS clients support a separate
inductive proof at atomic cuts. Each lane is identified by worker and
lane number. Unconfigured tail positions are permanently reserved.
A speculative destination consumes capacity without owning a job.
An occupied physical cell has one logical job. After extraction the
empty cell can still carry a live lease while an owner polls the job.
Transfer swaps the lease before releasing the displaced source bit.
Returning any bit requires absence of a job on that seat. Identity
freshness is global even when positions are reused.

This layer can prove disjoint ownership and capacity exclusion across
lanes, conditional on successful physical operations matching their
recorded cuts. It cannot identify a Rust Arc with a logical identity or
guarantee shutdown progress for a stuck poll.

[The atomic fleet proof](../crates/ritsu/proofs/atomic_fleet.rs) uses a
map keyed by worker and lane with a separate job map keyed by physical
seat. Each issued identity occurs at most once. Fresh staging requires
a new identity. An unconfigured tail position never has a job. Polling
and suspended jobs keep their credit while no longer occupying the
transfer cell. Abort precludes another Begin, including after Pending.
Closing a row cannot reopen it.

The proof lifts reservation CAS, packed publication and claim CAS, both
steal directions, close CAS and release fetch-or to this invariant.
Failed attempts leave the corresponding word alone. The real
`transfer_credit` swaps two leases. The source remains unavailable until
its bit is returned. A separate inline exit client uses the production
poll and cleanup selectors, typed body permission, returned mask bit
and result publication under the same ownership map. Returning Pending
preserves the physical mask. Rejected publication cannot authorize a poll.

The finite-prefix theorem permits any ordering of these logical cuts.
For ownership safety it overapproximates which claimed job the scheduler
may choose. Thread delivery and
complete implementation refinement are additional obligations. In
particular, the SC atomic clients and separate iRC11 histories are
distinct checks. This is not a complete weak-memory execution proof.

```sh
.tools/verus-x86-linux/verus crates/ritsu/proofs/atomic_fleet.rs
.tools/verus-x86-linux/verus crates/ritsu/proofs/atomic_fleet.rs --cfg duplicate_lease_control --verify-root --verify-function installation
```

The control keeps both jobs after a transfer. The uniqueness assertion
must fail.

## Claim authority decision

The source selection and transfer gap can be checked with an affine
map token. Key it by the claimed seat, record the current job serial and
the selected destination, and consume the token on extraction. A second
claim must not use that seat while the token is live. The producer and
thief still rely on the allocator and Rust ownership to associate the
logical seat with the physical cell. This proof adds no production
metadata.

`win_steal` issues a tracked claim only for a successful steal CAS.
`delayed` keeps its serial and both seats fixed over any finite sequence
of other operations that leave the pair alone, including seals and aborts
of the claimed task. The claim can span other transitions on the same
row. `install_steal` removes the exact typed job with the production slot
helper, swaps credit, returns the source bit and spends the claim.
The production acceptance check returns the job for destruction if the
destination stopped. An intervening abort also excludes a fresh Begin.
The control `ignore_destination_close_control` must violate that contract.
The proof requires the physical cell to match the claim, the mask to
match its source row and the observed close bit to come from destination
lane zero. The proof does not instrument the production worker to carry
these tokens or derive every observation from a common weak-memory trace.

## Rollback decision

The same typed cell can cover the failed-publication case. Check the
actual CAS result, remove the initialized value once on rejection,
retire the matching job and only then return the bit. The contract should
also show that retries and successful publication leave the payload
intact. The caller's ultimate destruction or recovery of the rejected
future depends on the Rust API and remains separate.

`offer_physical` now checks all three branches. A retry or successful
publication preserves the staged payload. A closed queue leaves its
word unchanged, transfers exactly the original payload to the producer,
and empties the cell. A failed admission enters Recovering, so the
worker cannot poll it or destroy it as an accepted task. `submit_cut`
then checks `never_started`, moves the typed future back to the producer
with `reclaim_body`, retires the serial and returns the bit. The other
path, rejection by a destination after a successful steal, still
authorizes cleanup of an already accepted task. See
[waiting spawn](vacancy-proof.md) for repeated retries and assumptions.

## Busy worker service decision

A finite admission bound is provable for one movable occurrence in an
open lane. Count successful busy ticks on one peer with a free executor
slot on every iteration. Include all victim visits, even visits to self
and extra probes after sparse scans. Charge the first probe of the
target lane to a distinct successful oldest claim unless the occurrence
was already removed. This requires access to destination credit, a fresh
observation of the target and CAS service at those probes. The existing
RMW history bounds successful oldest claims. Combine it with the
production rotating cursor and the cold-start delay to the next mandatory
probe. The resulting bound covers admission from the packed queue,
not service after migration, a stalled poll, park cycles or elapsed time.

`worker_visits.rs` now checks this bound for W workers and L lanes per
worker. The deliberately conservative upper bound is **238 × W × L**
successful busy ticks, starting at an iteration boundary after posting.
The proof uses at most seven oldest claims, W × L victim visits per
rotation including skipped self visits, and 34 ticks per visit including
a cold start. A visit can reset the tick allowance. Every tick strictly
spends it. `busy_service` sums over arbitrary interleavings of ticks and
visits and applies the packed occurrence theorem in `worker_priority.rs`.
The bound no longer requires priority claims after the occurrence leaves.
The `skip_priority_control` mutation removes the distinct oldest claim
at the target and fails the rank comparison.

The busy and cursor clients use the production turn and victim selectors.
Matching the full drive loop to the sequence remains a premise. In
particular, this bound assumes continuous busy turns with physical room,
no restart or shutdown, and the fresh, successful priority probes above.
It allows removal by another worker before the observed thief arrives.
It covers neither pinned work on a blocked owner nor subsequent poll
service. Run this with `IRC11_VERUS` set as in [memory.md](memory.md).

```sh
"$IRC11_VERUS" crates/verus-memory/irc11/worker_visits.rs
```

## Owner service decision

The owner case can reuse this accounting by replacing the peer ring
with the physical local lane rotation. Erase the draining flag only in
the virtual clock. Every actual busy turn zero still attempts a local
pop and has no preferred peer. Count FIFO removals at index zero
instead of oldest movable claims, so the same argument covers pinned
entries. Check the owner edit against the production packed shift.

The owner theorem `local_service` gives **238 × L** busy ticks through
removal, under the corresponding room and service assumptions for one
worker scanning L lanes. It checks `advance`, `owner_edit` and the
turn selectors. The history proof keeps the actual byte including its
affinity bit. Only removals at index zero consume the waiting position
budget. Counting arbitrary tail removals fails
`count_tail_head_control`. Both the owner and peer bounds use the same
finite clock, so the owner bound deliberately allows the peer's longer
cold-start delay.

## Drive projection decision

The order of the drive-loop admission branches can be checked directly.
Extract the production busy iteration and its local fallback closure.
Represent nondeterministic hits, capacity and published hints explicitly.
Check each emitted visit against the admission clock and fail on drift
in the two cursor loops. This reduces the trace premise to actual calls,
successful claims, observational freshness, executor room and continuity
of the busy run. It leaves the scheduling and kernel assumptions intact.

`scripts/drive-proof.py` extracts the preferred branch, fallback body
and successful tick update from `atomic_pool.rs`. It expands the
`Option::or_else` call as a conditional and substitutes an arbitrary
result plus a visit bit at each probe. It checks both virtual clocks
against the `tick` and `delay` definitions used by the history proof.
An arbitrary hint covers stale reads. The script checks the cursor
call sites for text drift. It does not verify the loop iterator,
atomic observations, executor capacity or callback delivery. Changes
that skip preferred service with exactly two workers or omit fallback
stealing on a full scan are rejected by the two mutation checks.

```sh
python3 scripts/drive-proof.py
```

## First receipt decision

The posted-ticket proof and the admission clock can be composed at
an installation boundary. The worker FIFO may already contain older
tickets at that point. First establish the exact source of a successful
pop and exclude a stale receipt for the new occupant. This requires
the worker to respect its rule that retirement follows a poll or
teardown. No retirement is allowed before the new job's first pop
during ordinary service. Then combine the two finite service measures.
Identity across thread dispatch and actual OS service remain assumptions.

The iRC11 root `worker_visits.rs` now includes `worker_first.rs`.
`admission_to_receipt` gives two separate bounds for a transferred
task. A busy prefix ending before the matching claim has fewer than
`238 * workers * lanes` successful ticks. After publication the first
matching live receipt is within `13 * allocated ticket words` visits.
The proof identifies the ticket's exact posting and generation even
with older bytes ahead of it. The receive view contains both the
original initialization and the destination's reservation. Allowing
a retirement in the protected interval fails the mutation check in
`scripts/memory.sh`.

The inputs still include a successful transfer, source release before
the first wake, an active schedule with removals clearing the lane's
ticket, and a sufficiently long service log (padding allowed after
selection). Each successful receive on the target word is backed by
the physical history before the first target pop. The premises exclude
retirement in that interval. This covers ordinary first dispatch.
Shutdown, a stalled worker, and arbitrary time between observations
have no such bound. The program-order edge carries visibility. Matching
the installed future's identity to this dispatch remains a caller
obligation.

## Recording concrete visits

Feasibility decision. The current tools can derive the service-log
premises by appending the results of the existing executable partition,
cursor, load and pop clients. The trace observer can be erased. Keep the
RMW history, callback progress and correspondence between the verified
clients and the surrounding worker loop explicit. Count a synchronized
load only if it changes the remaining service measure.

The iRC11 root now includes `worker_record.rs`. `record_install`
starts the erased log from the capacity partition and real packed send
decision. `record_other`, `record_load`, `record_retry` and
`record_receipt` preserve it across owner cursor visits, synchronization,
interference and predecessor removal. Every charged prefix stays within
the fixed service rank. `record_dequeue` runs the production slot
reconstruction and stale check. Reaching the target implies ordinary
dispatch with both transfer views and no free-vector push. A mutation
that discards this live job is rejected. These are finite clients of the
worker branches. The caller must identify the slot, map each successful
receipt to the correct RMW, and provide the next visit while service
is owed.

## First-dispatch cancellation

The current gate and abort-store proofs support a merged abort during
the initial notification burst even when the foreground ticket word
had predecessors. Generalize the empty-word client to an arbitrary
publication index. The no-new-wake guard case permits direct return of
the typed owning handle. Concurrent reposts still require the distinct
reclamation path. The ticket signal abort flag is separate from the
remote reply control word.

`worker_record_exit.rs` connects a merged ticket abort at any initial
posting to the gate swap, suppression of the user poll and return of
the same typed owning handle. The negative control forces the owner
to read the flag as clear. The complementary path enters the inline
job. The owner may still skip its user poll if the remote receipt was
disarmed before registration.

The typed `record_offer` client moves the occupied payload permission
through the source cell, replaces its lease and installs it in a slot.
The returned handle carries the slot, destination credit and an erased
history identity. `record_complete` consumes that handle after a finite
prefix. Its initial posting need not be at the head. The client checks
that the receipt selects the target, updates the free vector and region
count, and preserves the capacity partition. It invokes the same inline
exit sequence for body cleanup, destination lease return, publication
and disposal. Both reuse witnesses retain the initialization view and
the destination also sees cleanup. The returned permission identifies
the same allocation with an empty body.

The intervening worker iterations must preserve the slot and provide
the recorded history. The outcome and cleanup status are inputs, with
errors erased to a unit in this client. The empty permission is still
owned. The next proof can discharge it with the existing concrete
strong/weak counter client under that client's history assumptions.

`worker_record_disposal.rs` pairs the ordinary future allocation and
the explicit strong and weak handle registry with the erased initial
visit. The disposal client starts at the same initial visit, consumes
that owning handle, and returns only terminal histories of the two
counters and the observer result. The selected slot has rejoined the
capacity partition. For this client a withdrawal before publication
must have prevented registration. A captured wake can instead outlive
the owning job. Existing counter clients verify bookkeeping and
acquire/release operations for these representatives. The concrete
standard-library Arc implementation remains trusted.

An arbitrary-length delayed withdrawal is feasible to check by tracking
a spent generation through the suffix of its last gate gap and all
subsequent commits. A later append of that same local byte must use a
strictly newer generation. Keep the previous empty allocation live
through that append and use distinct gate histories for the stale
callback and the new registration.

`worker_record_reuse.rs` carries a captured wake and the old empty
payload through a withdrawal. Starting from a recorded retirement in
a particular gate gap, the argument tracks the spent generation across
the remaining gap and arbitrary intervening frames. A later push at
the same numeric slot has a strictly larger generation. The delayed
callback cannot mint a ticket. Final disposal returns both terminal
counter histories for the old payload without consuming the live new
job. The caller supplies the matching retirement and the two distinct
gate histories. The address argument requires nonzero payload storage.

The existing worker drive check also compares the normalized Rust
method bodies for signal delivery, abort, both poll-entry routes,
ticket dispatch, guard cleanup and executor shutdown with the reviewed
order. Five local mutations exercise those comparisons. This is a
source drift check. It does not prove the Rust parser, unwind behavior,
or that all executions construct the required iRC11 histories.

The Loom case `withdrawn_signal_can_outlive_same_byte_admission_and_route_selection`
in `crates/ritsu/loom/tests/ticket_words.rs` registers the old Arc
as the worker callback. It joins withdrawal, rejected delivery, ticket
quarantine, conditional Arc reset and publication on the same word.
A successful old claim has to drain before reuse. Otherwise the old
thread may finish after the replacement begins. This complements
`delayed_result_callbacks_cannot_poll_a_reused_tail_slot` in the
ticket executor tests, where real one-shot callbacks are forwarded
across several generations of one slot.

## Callback order in the armed scan

The core review found a concrete token consumer between the final scan
and park. A thief can reserve a destination lease and lose the source
race. Returning that unused lease may run arbitrary waiter code. The
worker must restore its own token after the callback returns. A failed
probe can therefore cost one extra rescan even when nobody was waiting.

The order is checkable. `scripts/drive-proof.py` extracts the two
production statements from the lost branch and substitutes an arbitrary
post-callback token and the unpark contract, preserving order. The
`park_token.rs` projection covers an arbitrary finite sequence of such
losses. A preexisting token survives. Even with no earlier token, any
loss leaves one. A negative control restores before the callback.
The source check also covers the lease destructor, the restore target,
and the successful admission branch leaving the armed state.

The projection assumes a returning callback and the thread token
contract. It excludes additional concurrent publications, which can
only set the bit between these operations. It does not verify that
every future callback site is included. The callback Loom cases in
`crates/ritsu/loom/tests/atomic_pool.rs` add a blocking consumer and
race closure or submission. The production stress test is
`crates/ritsu/tests/worker_park.rs`.

The other ticket worker uses the locked directory. A successful steal
runs both vacancy callbacks after unlocking the inboxes. A callback
may block while bounded shutdown reports that worker abandoned. Dispatch
rechecks the destination's closed flag after a successful transfer and
before installation. The `checked_transfer` cut follows the guard and
the exact uninstalled payload to the Stop boundary. An ordinary local
dequeue and an unsuccessful probe skip this extra lock. Removing the
guard must fail verification. The regression in `tests/spawn.rs` holds
both workers until the timeout, with one blocked inside the notification
for the stolen job. Neither that job nor any executor installation of
it may precede cleanup. The check does not prevent shutdown racing a
later event between installation and a tick.

The worker passes a present pool to dispatch. The
projected admission expression therefore requires a rescan, even when
the original local queue had no successor. A completed ticket tick
also continues before parking. The check extracts these two conditions
from `runtime.rs` and `runtime/ticket_pool.rs`. Controls remove the
pool test and ignore a successful tick. The result assumes the scan
with no admission and a failed ticket tick run no other user code.

## Abandonment after ownership transfer

`execution::abandoned_transfer` checks the closed-destination branch
with the fleet invariant. Here Install means the reservation moved to
the thief, before executor installation. After a destination Stop,
Release must account for the credit at that worker. The source remains
one credit lower, the destination returns to its former count and a
second Release is disabled. Retirement leaves one cleanup right and no
poll or ticket rights. Finishing the waiting slot transfers its exact
observer and installs the supplied cancellation once.

The proof uses the actual `transfer_live`, `release_live` and `finish`
operations. The counter decrement represents accounting for this one
return. The runtime can defer that decrement and drain other credits
together. The connection from the projected post-callback guard to
this particular Stop, identity of the dropped job, completion of user
destructors and eventual wake delivery remain assumptions.

`callback_interval` permits any finite enabled trace while the stolen
entry is inaccessible inside a callback. Other jobs can take arbitrary
steps, including refilling the source. This job can receive an abort
request and workers may stop. The new owner and the fresh, unpolled
rights must persist. A closed destination cannot reopen in that interval.
`retire_after_callback` then discharges the credit at the current
destination count, even if unrelated jobs changed it during notification.
Exclusive access to the held entry and consistency of the initial
installation remain premises.

The settlement uses `resolve_pair` with an unpolled worker route.
`consume_abandoned` runs the production `observe` transition, preserving
the exact observer and cancellation value. A second internal probe sees
only Taken. This second probe is a proof check, not a second public
join. The negative controls in `scripts/e2e.sh` withhold the destination
return or permit concurrent release while the entry is still held.

The production callback test also holds the thief before installation,
refills the source, and requests abort through a separate handle.
The victim stays blocked until the stolen job resolves. A stale abort
must preserve the replacement task, which then runs at its pinned owner.
This checks the abort branch without stopping either worker.

`callback_interval` also propagates any abort request inside the
interval to its last state. Starting from those held rights,
`abort_held` checks the physical ticket's enqueue and claim cuts,
excludes user Begin, and accounts for a single destination release.
It preserves an arbitrary different record and its worker, including
a job admitted at the original source during the callback. The Wake
label on enqueue and claim selects the existing queue-transition
alternative, not another invocation of user code.

The separate `unstarted_abort` client in `completion_queue.rs` follows
the actual disarm, begin decision, paired withdrawal or publication,
and receipt release. It tracks three independent typed allocations for
the handle, observer and cancellation outcome. A retained joiner
receives the value. Withdrawal takes the observer and forces publication
to return its payload. Both branches recover all three permissions with
no armed worker. This models resource identity at the transitions. It
does not establish the concrete layout or allocator behavior of Arc.

## Atomic transfer callbacks

The existing installation proof checks a consistent observation of lane
zero, including closure before a claim finishes. A release callback can
also close the destination after the old lease is returned. This later
observation needs a separate cut. The transferred entry must retain its
identity through unrelated lane traffic, including reuse of the old seat,
and through an abort of this job. A closed lane zero must remain closed
until the post-callback check. These finite claims are feasible with the
existing atomic fleet trace and the production `accept_claim` decision.
The trace must exclude other accesses to the held entry. Mapping the
actual callback execution into the trace and the final load remains a
caller obligation.

`callback_prefix` permits arbitrary finite enabled cuts that leave the
destination seat alone except for abort, including a lane seal on that
worker. The old seat has no exclusion. `after_transfer` applies
`accept_claim` with the final observation and the exact transferred
payload. Any earlier closure forces rejection. An abort at any point
disables a subsequent Begin even if the entry was accepted. A negative
control hides the observed close. These are post-transfer checks. They
do not retain the physical old mask permission across unrelated reuse.

The post-callback observation uses a permitted atomic load at a
sequentially consistent cut, decodes little-endian byte seven and checks
the closed flag. The drive projection checks the production control lane
index and the two queue accessors. The actual load uses Acquire. The
proof assumes its observed word corresponds to the selected history cut.
It does not supply that synchronization for arbitrary user callbacks.

The iRC11 `worker_seal.rs` proof covers the synchronized case. Given
a callback returning with the first close in its thread view and no
further lane modifications, `callback_seal` derives the closed byte and
the exact timestamp from the queue history and Acquire read. It does
not assume the read returned a closed word. `callback_reject` passes
this result to the typed rejection path. The destination release view
includes shutdown, source clearing and initialization. The payload and
handle return once, with the observer either selected or removed. A
negative control discards the observer. `callback_observe` produces that
read event using `queue_atomic!` on a weak atomic with its permission
and a tracked thread view. The caller still supplies the history, lane
identity, synchronization and composition of the two steps.

Without synchronization, `callback_read` permits every earlier open
timestamp. `callback_select` decodes the loaded word and proves that
acceptance returns precisely the same task and implies both an older
timestamp and absence of the close from the input view. Rejection
imports the shutdown view. This gives a necessary condition on stale
acceptance, not permission to start a task after an ordered shutdown.

The atomic pool Loom test `synchronized_callback_rejects_the_stolen_lease_after_close`
holds a real destination credit across release of the source. The
source callback returns through a gate opened after lane closure.
The test allows source reuse before the gate opens and checks both
masks and the identity of the rejected lease.

`worker_arc.rs::reclaim_rejected_transfer` follows an initialized body
permission through the stolen packet, synchronized close, worker exit
and final strong and weak release fences. `cancel_after_transfer`
calls the same exit client as the installed path with the worker
disarmed, and verifies that no poll or wake ticket is due. A negative
control enables the poll. The final view contains the initialization,
source clearing and destination close. This composition assumes that
the caller links the observed lane, both count histories, the worker
release and the implicit weak release to this task. It models successful
in-place clearing and does not verify the Arc layout or user destructor.

## Terminal closure under fleet interference

The atomic fleet's callback cut can be composed with `finish::poll_exit`
using the actual transferred body permission. A closure at any prior
prefix must entail disarming the worker, consuming its returned seat and
settling cancellation on the same identity. A fresh queue load and
mask update need separate permissions. Supplying both at the final
callback cut is feasible with the SC atomic client. Tracing their
provenance to the weak histories remains a separate obligation.

`reject_callback` passes an exit record with an initialized body through
the post-transfer check and consumes its exact seat on rejection. The
mask update frees it, the issued identity stays retired, and every other
live worker entry has a different serial. The control misclassifies
successful cleanup as failed. The caller supplies the locked exit record
and destructor outcome. The proof does not require that a mutex was held
across user callbacks.

`never_restaged` starts at the returned fleet state or any consistent
state with the same retirement fact. At each prefix of a later enabled
trace no seat supports any worker operation for that identity, even after
reuse and migration. The control allows staging an issued serial. This
is an identity theorem, conditional on the production generation scheme
satisfying the staging freshness premise.

## Pending across abort

A running poll can overlap any number of unrelated actions and repeated
aborts before returning Pending. The same held-seat induction can
preserve its poll identity while worker disarming selects the registered
wake once. The credit and body permission must survive Pending and the
cancelled generation must not begin a new user poll. The scheduling of
the cancellation turn is a separate progress assumption.

`suspend_aborted` accepts an abort event anywhere in the finite poll
interval. It disarms the worker twice to check observer uniqueness and
calls the shared poll exit with Pending. The same body and seat return,
the mask is unchanged, and the suspended generation permits
Destroy while excluding Begin. A control returns the result of
the redundant disarm in place of the original wake. The proof assumes
the control record corresponds to the named running generation.

The test `abort_during_a_stolen_poll_cleans_up_after_pending` blocks
the thief's poll while filling its source again. It aborts twice and
unblocks that same poll to return Pending without scheduling a wake.
A second user poll panics. The destructor must run on the destination
and the next pinned job must run there without disturbing the source.

## Delivering the cancellation turn

After a disarmed poll returns Pending, one delivered cleanup turn should
settle a waiting joiner even if other workers changed the mask in the
meantime. This is a finite safety claim. The receipt client supplies
the actual decision to skip polling, and the exit client can check the
body, mask and observer operations. Delivery and reacquisition of the
exclusive body guard remain premises.

`suspend_then_cancel` composes the disarm and Pending return with
a second finite interval before `cancel_turn`. It threads the same
physical mask permission across both calls, requiring the same mask
value at their boundary observations. Other rows can change freely.
The production `worker_plan` denies another poll and the exit path
releases the seat, clears the body and publishes the cancelled outcome
to the waiting parent. Observation consumes the handle and the retired
serial cannot be staged again. A control reopens the worker registration.
This claim assumes the held body and waiting joiner are not withdrawn
between the two turns and identifies cancellation at the unit-error
projection. It does not establish arbitrary mask interference, callback
delivery or deallocation of outstanding external handles.

## Changes to the same free mask

Another worker can claim a different seat in the same lane during the
gap before cancellation runs. Replaying any finite list of reservation
attempts using the existing atomic permission can rule out duplicate
claims and verify that the terminal release preserves each winning bit.
This checks one class of mask interference, with queue words and
publication held fixed. The caller must account for the successful
reservations after this cut.

Before delivering the cancellation turn, `suspend_then_cancel` now runs
`claim_siblings` with the same mask permission. Every candidate uses the
checked reservation CAS. Stale observations return no index. Successful
attempts yield distinct configured indices, excluding the pending job.
The final release leaves all of them reserved and frees the pending
job's seat. The control names that job as a winning peer instead.

`returning_a_stolen_credit_preserves_a_competing_pair` adds the crossing
case in Loom. It races the final lease drop against two claims, allows
the original position to be taken again, and checks the exact remaining
bit, old source reuse and eventual return of both masks.

## Ready after abort

The same poll interval can end in Ready after a cancellation request.
This race has a different observable outcome from Pending. The existing
exit client and shared receipt operations can distinguish a retained
joiner from withdrawal before publication. They should establish who
owns the value, the armed worker callback and the displaced parent even
when body cleanup fails. The user's poll outcome and destructor outcome
remain inputs.

`ready_after_abort` selects the armed worker once and uses the same
terminal step to return the credit. With a live receipt and successful
cleanup, the joiner observes the value. Withdrawal moves it to the
undelivered result. Failed cleanup moves the value to the discard path
and replaces the public result with an error. A control loses the
joined result. The controlled-transfer tests check withdrawal after
abort and a panic in the future destructor after returning Ready. Both
require dropping the output on the thief and preserving the refilled
source. The latter checks the specific panic message outside the
unit-error projection.

## Rejected transfer with a retained weak handle

The count client can execute the last strong and both final weak
decrements after a synchronized rejection, instead of taking their
resulting views as inputs. A tractable case holds one worker strong,
the implicit weak and one escaped explicit weak. The withdrawn receiver
does not retain a strong count. The earlier count histories, release
view of the worker and thread ownership of the explicit weak remain
premises.

`counter::rejected_with_weak` threads a fresh payload through
`cancel_after_transfer`, then executes the strong release, implicit
weak release and explicit observer release using the original counter
permissions. It checks both terminal count locations and values, the
observer handed back on withdrawal and visibility of the close and
source clearing on the final thread. A control omits the implicit weak
release from the history given to the observer.

## Constructing the lease release event

A closed-lane proof that accepts a completed lease history cannot
establish that the releasing RMW appended the expected bit. It is
feasible to derive this event from the prefix ending at the current
mask permission. The prefix must contain the successful reservation,
no intervening grant of its bit and the dense atomic history through
the current frontier. The caller still owns the sole physical lease.

`counter::release_credit` uses the worker position decoder, the mask
bit helper and an actual weak atomic fetch-or. It extends the prefix
and derives the held lease and clear predecessor bit. Replacing Release
with Relaxed fails the production ordering check.

`counter::reject_credit` starts with the transferred job and synchronized
callback view. It reads the closed control lane, clears the body, issues
the release, derives the visibility chain and settles the observer. The
caller now supplies neither a closed read event nor a completed
destination release. The current credit, source history, association
of the mask with the destination worker, callback synchronization,
successful in-place clearing and physical callback effects remain inputs.

`counter::reject_last` passes that same tracked worker view and cleared
body permission to the last strong and implicit weak decrements. No
extra thread view is supplied between reading the shutdown lane,
returning the credit and reclaiming the body. This endpoint requires
a withdrawn receipt. It handles no external weak or one retained weak
with a separate release view. In the latter case the initial weak
count is two. The implicit decrement leaves empty storage attached to
the explicit observer and the last observer's decrement consumes it.
The earlier explicit weak client uses the same release helper with
a supplied lease event.

The runtime check
`withdrawal_during_transfer_drops_the_body_with_an_escaped_abort_handle`
holds the thief in the release callback, closes admission, withdraws a
registered parent and keeps an abort handle past body destruction.
A thread-local guard signals after the worker stack has been unwound.
A later abort must neither poll the removed job nor notify its parent.
This checks the observable lifetime boundary on every stealing backend
without relying on timing or a memory address.

## Reusing a seat after cancellation

A later producer may attempt publication through the seat of a cancelled
generation. The current queue word permits a stronger result than a
stale snapshot. There are two outcomes at a cut with no intervening
modification. An open lane publishes the fresh body, a closed one
returns it unstarted and restores the credit. The current proof clients
can link the mask permission, physical slot and queue observation while
excluding the old serial on both paths.

`reserve_replacement` starts one operation earlier. It takes a nonempty
free mask, loads it, and uses the production reservation attempt to
derive the selected seat and remaining mask. Rollback receives that
same mask permission. No free bit for the chosen seat is assumed after
the CAS. Production `restore` and `locate` select the same byte in the
flat inbox even on a short final lane. A mutable projection of that
vector frames every other cell. This sequential client requires exclusive
access to the vector. Concurrent permission splitting and interference
between cuts remain separate obligations.

On rejection, the mask postcondition is equality of the full byte.
The selection lemma identifies the missing bit after reservation,
and the returned lease uses the same index in the physical fetch-or.
The submitted serial stays spent even though the payload, queue and
free mask were restored.

`finish::cancel_reuse` connects the previous owner's terminal turn
and receipt consumption to a second submission on a saturated lane.
Selection of exactly the released byte follows from the singleton
mask and the production selection lemma. If still open, the lane now
holds a different serial at the same physical position. If sealed,
the new body is returned and only that one bit remains available.
This composition excludes an intervening producer during reuse.

The one-seat runtime regression keeps both forms of abort handle and a
cloned worker waker past cancellation. It consumes those capabilities
with the new job live. A third submission must still report full. The
new job then completes normally and capacity admits one further job.
This exercises the public lifetime boundary on every worker backend.

The replacement proof now exports the resulting pool witness through
the physical stage and reservation calls. Its mask and queue word
are constrained by the returned permissions. `exclude_retired` applies
the finite-history induction to that witness. No modeled later worker
operation, including abort, is authorized for the previous serial,
even after further transfers or reuse. Matching Rust wake capabilities
to those abstract serials remains a separate obligation.

## A direct weak observer across same-seat reuse

For two serials representable by the control marker, `cancel_reuse`
now carries the previous embedded wake and one direct weak handle past
the replacement attempt. A linear `Tail` retains the drained allocation.
An upgrade is still possible while the wake is alive, but the shared
`disarm` operation must yield no callback. A second attempt after the
last wake release observes zero. The final weak release consumes the
pointer permission. On an open lane the new packet still owns its
distinct live control and complete future. After rejection only its
future returns, and its unstarted control is retired.

The physical SC witness represents the Arc contract. The caller supplies
the association between the old receipt and control, and between the
new serial and its control. This does not verify the Rust allocator,
trait-object dispatch or all permutations of the two decrements.

The same execution now includes a positive number of weak compact
handles and an optional successful upgrade before observer release.
`drain_relay` moves the exact target receipt out of a physical relay.
`finish_relay` consumes the remaining rights after the seat has changed
hands. A delayed CAS cannot upgrade the dead relay, although the direct
weak handle can still reach the drained target while its wake survives.
A negative control resurrects the relay count and must fail at that CAS.

Loom starts with the previously upgraded direct handle and races its
request against release, fresh submission and delayed publication of
the old result. The sole lease and atomic cell are physically reused
before publication. The old worker callback is selected exactly once.
The second callback remains armed and the seat unavailable to a third
producer until its new owner releases it. Loom checks scheduling after
a successful upgrade. The counter proof checks upgrade and destruction.

`finish::callback_reuse` places the new submission inside the actual
`exit_steps!` release hook, after payload disposal and unlock but before
publishing the old cancellation. Both lane outcomes preserve the old
parent notification and cleanup result. A negative control resolves
early and must fail inside the callback. The synchronous callback and
its return are inputs. This is a safety check and does not assert that
arbitrary user callbacks terminate.

The corresponding runtime test parks a full-capacity submitter and
aborts the sole live job. The vacancy callback re-polls the old join
and submits a replacement directly. It must find the old join pending,
the new submission successful, and eventually receive the old cancellation
and new value. This runs against every worker constructor.

The weak-memory client now probes the strong count between the implicit
and retained weak releases. On the last strong owner's own thread view,
the Release RMW advances the timestamp to the end of the dense history.
A Relaxed load therefore reads zero. Substitution of a read taken
before that decrement is a negative control. This synchronized read
does not constrain a concurrent observer lacking that timestamp.

## Owner scanning through occupancy marks

`scripts/driver-token.py` checks the complete owner pop loop and projects
the production selection offset, start mask and cursor advancement.
`first_mark` proves that the resulting lane is the first marked lane
within the filtered word, assuming padding is clear. `visit_mark`
relates a preceding lane to the exact distance spent before the next
probe. `service_upper` covers the nonwrapping one-word case with a target
that stays marked and any number of changing lower-priority bits. At
most the initial distance plus one visits are needed. A preceding live
job may end an individual pop earlier. The bound counts visits across
such calls. It assumes the owner resumes and the target remains marked,
and does not assume any particular other word contents.

The multiword extension projects the modulo index for every scan step.
`scan_to_mark` accepts a sequence of independently observed words,
including the two observations of the split word. Only the observation
that can actually select the target has to show its bit. Clear padding
on a partial last word remains a precondition. The returned lane must be
present in its own observed word and precede or equal the target in cyclic
order. `service_turn` uses that result to decrease the owner distance on
each miss, and `finite_skips` bounds any sequence of such decreases by
the initial distance. Selection stops the rank argument. Whether a peer
has already taken the selected job is a separate question. Negative
controls replace the first marked bit with the word base, freeze the
owner cursor and repeatedly read the first word.

Loom also exercises the production mark lookup and cursor advancement
with 65 and 129 queues. A producer concurrently changes three nearby
bits while the owner retires stale marks. The pinned target at lane
zero stays visible, including when the first word is read twice. It is
reached within four visits from the last three lanes.

`mark_edit` projects the publication OR and the lane offset from
`Marks::set` and uses the existing checked retirement. Every other bit
is the union of its previous state and concurrent sets. `replay_marks`
starts from an empty word and preserves clear padding through arbitrary
finite edits with at most one publication during each clear/recheck.
The general single-edit lemma permits any padded peer mask. This
supplies padding for scans of these histories, without a claim that
every production history has already been mapped to the replay.

The capacity check pins the constructor's zero initialization and
`div_ceil` argument. Its quotient projection avoids an overflowing
addition and derives the scan length and index addition bounds for
every positive machine-width capacity. A zero count has no word and
never enters the nonempty owner service client.
