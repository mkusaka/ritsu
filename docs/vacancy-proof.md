# Waiting spawn verification

## Backend removal and verification tooling

The default mutex checks share `scripts/vacancy-proof.py` with the
experimental admission checks. The default clients use
`proofs/vacancy.rs`, `proofs/support/locked_fleet.rs`,
`proofs/support/linked_fleet.rs` and `proofs/support/terminal_reply.rs`
under `crates/ritsu`. They also import
the fleet, return handshake, admission links and raw allocation proofs.
Keep the physical and terminal modules and their mutation checks when
relocating these files. The generic retry loop can take the target scan from
`Spawner::submit` and the paired notifications from `Reservation::drop`
when the experimental admission code is removed. Only the separate
claim, rollback and seat checks depend on that backend.

## Feasibility

The locked waiting map, ticket identity, separate cancellation and
forwarding cuts, and ownership of a generic future across poll attempts
are checkable. Project the production closures with the mutex already
held, and treat successful submission as an ownership transfer. A
pending poll must return the original unstarted value to the waiting
future. A released waiter owns no capacity. On cancellation a missing
map entry obliges a fresh oldest selection, which must account for
intervening queue changes. A close detaches the current map. Later
registrations recheck admission after registering.

The pinned weak-memory verifier does not support sequentially consistent
fences. State their total-order and coherence requirements explicitly and
derive the two-party no-miss property from them. Keep the production Loom
tests for both fences and for multi-waiter interactions. BTreeMap and
mutex semantics, the finite ticket counter, callback delivery, OS
scheduling and the runtime's actual allocation and cancellation behavior
remain boundaries. FIFO selection by ticket is not a starvation bound
against new synchronous arrivals.

## Verified cuts

`scripts/vacancy-proof.py` reads the production registration, cancellation
and waiting retry closures and the error accessors. It expands the lazy
ticket insertion and replaces calls to the submitter with an arbitrary
outcome. Success transfers F to runtime ownership. Full puts exactly F
back into the poll state. Other rejections return F. The model does not
inspect or clone F. Re-registration keeps the same ticket, replaces
only its waker and reports the exact map length while locked. Cancellation
removes a parked waker or issues a forwarding obligation. A subsequent
oldest selection uses a fresh map after arbitrary interference. Closing
returns all current wakers and empties the map. The proof models
`pop_first` by the minimum-key contract and removal. The production
shutdown swap moves the complete map into the callback loop and leaves
an empty map under the lock. The script checks these call sites, lease
release, shutdown order and the two fence placements for source drift.

For the two-atomic handshake `no_double_miss` uses a separate modification
order per location. A read seeing a value strictly before a write in
that order constrains the enclosing fences. Both reads cannot miss
while the waiter remains registered and a valid slot remains available.
A later removal or capacity claim may change that result. This is a
conditional coherence argument, not an iRC11 verification of SeqCst
fences. The Loom tests compile the real vacancy logic. The spawn
integration suite checks rejected ownership, queue position, shutdown,
cancellation, concurrent submissions and detach across backends.

```sh
python3 scripts/vacancy-proof.py
cargo nextest run -p ritsu --test spawn
cargo nextest run --manifest-path crates/ritsu/loom/Cargo.toml --test vacancy
```

The controls remove forwarding after a wake, discard a full submission
and omit one fence-order constraint. Each must fail its own postcondition.

## Rejected publication decision

A producer can lose a race with close after taking a physical lease.
The typed cell rollback proof is composable with the inline runner's
unstarted check and body move. Only successful recovery of an empty
allocation and a live future should allow the bit to be returned.
The unused join is never exposed. The subsequent target search can
retry with the original value. Trait-object dispatch, downcast to the
type passed at submission, mutex exclusivity and Drop remain Rust
premises.

`worker_reclaimed.rs` now runs this cut using the original body type
and an affine permission for the physical cell. The mutation that
returns the seat while the body is still in the runner fails the
release precondition. See [producer rollback](e2e.md#producer-rollback-after-closure).

## Multi-worker retries

The SC client `atomic_fleet::submit_cut` separates producer recovery
from cancellation after acceptance. On a failed publication the
producer gets F, this serial leaves the live map, the bit becomes
free and no Begin or accepted-task cleanup is allowed. It uses the
same inline recovery bodies as the weak-memory client.

The waiting proof projects the atomic target loop over a finite list
of attempts. A target may be closed, full, successfully reserved but
closed at publication, or accepting. The per-target publication outcome
is the interface to the two separate cell clients. A raced closure
recovers F and continues. Accepting transfers F once. Exhaustion
returns exactly F with Full if any capacity attempt failed, otherwise
Closed. The retry and registration checks use this scan directly.
The mutation returning immediately after a raced closure must fail.
This does not verify the scheduling hints, the outer target iterator
or the implementation behind the locked backend.

## Shutdown delivery decision

The closed queue supplies a finite snapshot. Check the per-key delivery
and recheck actions with the same map-ownership and retry clients as
above. A rank can then account for the entire detached batch despite
arbitrary delivery order and intervening cancellations. New arrivals
must scan after closure and do not join this snapshot. Eventual return
of wakers, successful wake delivery or cancellation, and a fresh poll
of a notified task are fairness assumptions. This cannot guarantee
progress through a hung callback.

The executable cuts and `temporal/vacancy.rs` share
`proofs/shared/vacancy.rs` in verus-async. Each detached key starts
with two obligations. Removing exactly its waker and completing delivery
leaves one. A fresh post-close scan on its original ticket returns F
with Closed and removes the second obligation. Cancellation can discharge
that second obligation directly. Under weak fairness of service, the
batch drains entirely. Retaining an issued callback in the map fails
`repeat_detached_control`. This result applies to the finite set detached
by close. Wakers already extracted by a racing releaser require separate
delivery. The consuming iterator is projected to one removal per key.
A hostile waker that fails to schedule its task need not satisfy fairness.

## Forwarding after cancellation

One release can wake several tasks in sequence if each selected task
leaves without using capacity. A finite bound follows for a cohort with
no new registrations except a selected task rechecking to accept a
free slot. Parked cancellations can interleave at any point. The branch
that removes a selected waiter must return an outstanding call to
wake the oldest again. A racing synchronous claim can consume the slot
and end the argument. An individual waiter need not win under continuing
competition.

`relay_selection`, `relay_cancel` and `relay_claim` use the same
projection as the shutdown theorem. Two units per parked entry and
one for an outstanding selected ticket bound the number of relevant
transitions. Selecting removes an entry. Cancelling a selected ticket
hands the notification back without reintroducing the entry. Cancelling
a parked ticket removes only that ticket. Under weak fairness this
sequence reaches a successful claim or runs out of waiters. The
`lost_forward_control` mutation admits a cancellation without forwarding
and breaks strict descent.

## Handshake and delivery composition

Treat the mutex operations as a history of maps. A target that did not
cancel can disappear only by extraction or shutdown. Combine that
invariant with the fence argument for one newly returned seat. If the
slot stays available but the waiter reads zero, either an earlier cut
took its waker or the current release must select a ticket no younger
than the target. This strengthens the two-party argument without assuming
that the map stays fixed between the atomic count read and the lock.

`release_check` now proves this disjunction for an arbitrary valid
interleaving. Registration, withdrawal, oldest selection and close
produce the same history edits as the earlier executable cuts. The
minimum-key client uses the verified key iterator order on u64. As
before, `pop_first` is projected to this key search plus removal under
one lock. The new control ignores a positive count of exactly one and
must fail the delivery condition. The map history must correspond to
the modification order of the count stores. Relating those orders uses
the mutex contract.

## Global and worker-specific queues

One atomic lease release fences once. First it signals the global
admission queue, then it offers the same availability to the pinned
queue for that worker. A callback between them may change either map
or even consume the last slot. The shared fence can be reused for
both count loads. This is checkable with independent waiter histories
and one physical free mask history.

The `paired_release` projection extracts both calls. It considers a
registered waiter on each line that read a full mask. Either the mask
became empty again after publication, or both queues independently
satisfy the earlier delivery condition. The waiters may have identical
numeric tickets. A control discards only the pinned selection. The
source check also guards the locked worker release and the transfer
that offers the victim's returned capacity. Neither queue is granted
the slot by a callback. Continued competition can still cause retries.
The caller must supply coherent histories, the common fence and
return from each callback.

The Loom case `a_reentrant_global_claim_cannot_suppress_a_pinned_handoff`
uses the real waiter queues and a synchronous global callback that
takes the only credit immediately. Cancellation of the first pinned
waiter races that release. Its successor must be notified, fail to
acquire the occupied slot, register again and acquire the next release.

## Entry to the first retry

The production `admit_wait` starts with a checkpoint and a fast
submission before constructing a ticket. At the cut after that checkpoint,
the two finite offer scans can be composed. A terminal first scan must
skip registration. Full on the first scan must enter the registration
path with the original future, and a second Full must preserve it next
to a fresh ticket. A successful retry or observed closure must consume
the ticket. For the contiguous projection, no worker removes the key
between insertion and cancellation. The forwarding proof above covers
intervening removal separately. Future construction, the checkpoint and
compiler-generated async storage remain external.

## Closing a selected member

`close_member` composes detachment, consuming-iterator yield, the retry
that observes closure and final withdrawal for one arbitrary original key.
It returns the old callback at delivery, the newly registered callback
at disposal, the exact unstarted payload with Closed, and the untouched
remainder of the detached cohort. The live queue is empty after withdrawal
and the temporal debt drops by two. A mutation exchanging the two callback
identities must fail. This composition assumes no intervening edit to the
live queue. Concurrent selection and cancellation use the separate relay
and issue-history checks above.

The production test `graceful_close_allows_synchronous_rescan_inside_the_detached_batch`
fills a worker, registers two submitters and panics the earlier callback.
The next one polls its own submission from inside close, recovers the
original future and checks that shutdown never invokes its replacement
observer. It runs on every worker backend with a wall-clock guard.

`pending_until_shutdown` carries the registered ticket and exact future
across both cuts. Given two Full scans followed by a closed observation,
it returns the initial parent callback, the retry callback, the unchanged
user payload in the closed error and exactly the unrelated original
waiters in the remaining batch. The proof quantifies over those waiters
and scans. It does not discharge delivery fairness.

## Repeated Full observations

Each retry of the oldest waiter can either replace its registered
observer or follow a prior selection that removed it. The two paths are
checkable over an arbitrary finite list of Full scans using the existing
map and retry clients. A useful invariant must preserve the issued key,
unchanged younger observers and exact unstarted future, and account for
the displaced or selected observer at every step. It cannot guarantee a
free seat when competitors take every opportunity.

`retry_history` takes a stack of arbitrary length, oldest attempt last,
and returns observers in retirement order. `refresh_oldest` obtains the
actual minimum key before selection. The control misclassifies a
delivered observer as merely displaced. A fresh wake after the final
scan or closure is a separate transition.

A displaced observer can run code between registration and submission.
The production regression `replacing_an_observer_can_close_admission_before_the_retry`
gives its destructor the runtime. The destructor closes and joins the
workers while the next observer is already registered. On both global
and pinned queues, closure must wake that observer exactly once, return
the same unstarted future and leave no accepted payload behind.

The Verus cut `close_during_register` composes the same interleaving.
The displaced callback owns the old observer. The consuming iterator
delivers the replacement before retry observes Closed. The missing key
on cancellation then creates a forwarding obligation, discharged on an
empty queue in this cut. Other detached entries remain intact. The
destructor calling close and the notification delivery are supplied by
the environment. A control swaps the old and replacement callback.

## Admission after competing transfers

A release can follow any finite sequence of Full scans. The map,
observer history and fence clients can show that a still-available
credit selects the oldest registration, given no intervening delivery,
and that an accepting retry consumes the original future exactly once.
The proof should preserve younger observers and distinguish the selected
observer from the one retired when the successful retry drops its
ticket. It cannot force a later admission scan to win a competing CAS.

`settle_oldest` uses the actual minimum selection, register, retry
and cancel projections. At the final registration the caller supplies
the joint map and mask histories, including the order of both fences.
No earlier selection of that registration and no later zero mask
allow the release proof to choose the current oldest observer.
An accepting scan then retires the replacement and preserves every
other map entry. A control swaps the released and retired observers.

A second selection can occur during registration itself. The production
regression `a_release_during_registration_forwards_the_selected_retry`
drops the displaced observer to unblock the occupied worker, then waits
for the new observer to be called. Even if the retry takes the returned
seat, dropping its absent ticket has to signal the next waiter. The new
task stays pending until this check so its own release cannot satisfy it.
This interleaving is checkable with the existing register, selection,
submission and cancellation clients, assuming callback return.

## A panicking admission observer

An isolated wake failure previously consumed the only release signal.
A younger waiter could sleep indefinitely while the slot stayed free.
The recovery path can be checked at each queue update. Take the largest
issued ticket with the original minimum and visit strictly later tickets
up to that limit, stopping at the first callback that returns normally.
Reentry may change the map or rearm a ticket. The cursor and ceiling
bound this traversal independently of those edits. As for pop_first,
ordered BTreeMap lookup, callback return or unwind, and mutex delivery
are premises. A callback that suppresses the signal and returns normally
cannot be detected here.

`retry_release` checks the actual removal, callback branch and cursor
assignment. Every selected key comes from the current map. It is above
the prior failure and at most the original ceiling. The distance to
the ceiling strictly decreases on each failure even if the map has
changed. A returning callback stops selection. Newer entries and a
rearmed failed ticket remain untouched at this cut. The same map
history relation used by the admission fence proof now records a
fallback selection as delivery of the selected observer.

Loom races a release with cancellation after two deliberately failing
callbacks. Either the departing waiter is skipped or its ticket drop
passes selection on. The oldest surviving waiter must receive the only
available slot before its successor is woken. The test adapter catches
only the injected panic type and rethrows model failures.

`reentrant_failure` combines minimum removal, re-registration of the
same ticket, first registration of a new ticket, and the bounded
successor update. Both newly installed observer values stay in the
queue. The original callback and any successor leave exactly their
own entries. The range result remains a standard-library premise.

## Mutex admission and retained payloads

The default submit path has enough information at one inbox lock to
check refusal, draining, saturation, reservation, FIFO ownership,
movable accounting and owner notification. Project those statements
from `Spawner::submit`, reusing the production live-count operations.
A failed attempt must return the exact future and leave every queued
job and waiter untouched. A successful attempt must append that
future with its reservation and move only the prior owner waker out
of the inbox. The mutex guard, count returned by the atomic drain,
heap allocation, admission deque operations and identity supplied by
the reply constructor are premises at this boundary. Independent
queue and return proofs cover some of those operations.

The registered pinned retry then calls this same admission projection.
A still-full inbox restores the original payload in the pending future.
Closing returns the payload in the terminal error. A drained credit can
admit a previously blocked submitter, consuming its payload and moving
the prior worker waker exactly once. Negative controls flip the queued
mobility flag and remove the restoration on a full retry.

For a nonempty queue the owner dispatch projection preserves the live
charge even on a successful claim. It checks the preexisting worker
waiter, closed and unavailable branches, exact FIFO head, remaining
work and clearing the final movable hint. The empty scan and cross-worker
transfer have separate clients in the drive checks.

`pinned_turn` composes enrollment, a single returned credit, the
registered retry, owner dispatch and ticket withdrawal on a one-credit
lane. Under the explicit no-interference cut the consumer takes the
original payload and matching join identity, the previous owner wake
is emitted, the next owner wake is installed and the refreshed vacancy
observer is withdrawn without relaying. This schedule witnesses a
successful path. Intervening callbacks require the separate relay and
retry history proofs.

`cancelled_turn` carries the claimed separate task through an abort or
join withdrawal before its first poll. The checked worker plan denies
the poll. The projected clean pinned-destructor path retires the payload,
takes the reservation and resolves the live result pair. A withdrawn
observer is retired once, while an attached observer receives the
cancellation wake. The final inbox cut drains the single returned credit.
The reservation and cancellation share a ghost task identity. This
client assumes successful user destruction, a live shard and no intervening
credit drain or owner waiter consumption. The shared publish and drain macros
execute on SC pending and gate permissions initialized to an empty
return window. The publish clears the prior gate and the first drain
consumes exactly one credit. A second drain cannot consume it again.
The cancellation mutation suppresses this final handoff. The concurrent
multi-publisher and weak-ordering clients remain separate.

`release_window` makes the publication token explicit between the
successful shard upgrade and the next consumer drain. The projected
reservation destructor first tests the exchanged gate, moves the owner
waiter only if armed and offers the oldest general and pinned tickets.
Here the observed counts are current and callbacks return normally.
The earlier handshake and callback clients cover stale counts and
reentrant failure independently.

## Induction over locked workers

The physical locked inbox can be related to the existing fleet induction
by an injective sequence of admission identities. The serial here is
the tag of the reply and reservation pairing. Its freshness across
reuse is a premise. Pending credits explain the gap between the physical
live count and the logical held count. The bridge is inserted into the
fleet proof module during projection to use its private definitions
without duplicating transition rules. The first checked cut takes an
enabled admission on an arbitrary consistent fleet, invokes the actual
locked admission projection and preserves the relation and fleet invariant.

A checked owner dispatch uses the physical head to establish the
enabled install action. An index-removal lemma proves that the remaining
sequence has unique identities and its set is the old set minus exactly
the claimed job. The held count and all pending credits stay unchanged.

For a successful steal, the source deque supplies the newest movable
index. The script checks both lock acquisition orders and projects the
destination drain, admission guards, removal, reservation rebinding,
hint edits and shared live-count transfer. Only the destination drains.
Arbitrary pending source credits survive and the installed identity is
held at its new owner before callbacks. A control rebinds the reservation
to the victim and must fail.

During an installation callback, every represented physical FIFO
excludes the transferred identity at every cut in an enabled fleet
history. Other jobs can be admitted, stolen, polled or released while
the callback runs. A destination close permits retirement only there.
An abort can leave an unrelated replacement at the victim. The checked
release preserves that job and its worker's entire inbox.

If the recheck permits a first poll, arming the worker consumes the
claim. A request delivered during the poll or after Pending reaches the
same queued cancellation state upon delivery of the returned worker wake.
A successful poll instead may finish despite the request. The concrete
pair resolution and observations use the slot-to-rights refinement
through publication, destruction, first join and a repeated observation.
Induction rules out a second admission, claim or release of this retired
identity through every later enabled fleet history.

These clients assume the checked identity mapping at each physical
sample, the current close and cancellation observations, delivery of
extracted wakes, and successful destruction on the clean paths. They
do not prove eventual service or construct an execution history from
arbitrary machine instructions.

Capacity can also return before the result is published. For a running
task whose released record still owes a result, `release_interval`
allows arbitrary enabled interference from other jobs, requests and
closures. Resolving the old pair after a replacement acquired the credit
preserves the replacement's record and every worker's inbox.

## Conditional FIFO service

The checked admission, dispatch and steal operations each export their
physical queue edit. A target initially at zero-based position `p` must
be claimed within `p + 1` successful head removals. This bound holds
across arbitrary appends, unchanged cuts and intervening interior steals.
An interior steal of the target already satisfies the claim. No scan
without physical progress counts as service. This is a conditional
bound on a still-serviced lane. It assumes the worker remains available
or another worker continues removing heads. Shutdown and the time until
a claimed future finishes are separate obligations.

The lane service control charges an unchanged queue and must fail. An
admission client applies the service bound to the exact serial issued
by the projected submit, using the inbox capacity as a uniform bound.

## Closed lane disposal

Closure moves the owner wake while retaining the queued identities.
After any intervening callbacks, detaching the closed queue transfers
those identities to the local destruction batch. A separate client
allows any deletion order, supplied as valid indices into a shrinking
batch. Each selected identity takes one logical release and one SC
pending increment. The parked gate can request a wake only once.

A competing count reader can drain returns between callbacks. We can
check this at the atomic cuts by carrying the same pending and gate
permissions through each increment and swap. Every true entry in the
supplied drain schedule inserts a drain before that retirement. Missing
entries skip the drain. At every boundary the physical live count plus
initial credits and completed retirements equals the original live
count plus undrained credits. The final drain leaves only the owner-local
charges. A control retains the obsolete credit count after a swap.

The model exports retirement tokens in place of running destructors.
It assumes a reachable shard with no other publisher or new scan
registration during the batch. A count reader completes each drain
between modeled increments. Racing operations within a macro and
the translation to production memory ordering remain separate from
this SC composition.

## Concrete admission links

A second client in `fleet::execution::physical` imports the production
`AdmissionDeque` proof. It reads each typed packet in linked order,
establishes that the link's movable flag agrees with the packet policy,
and checks that both properties survive growth, link reuse and unlink.
The issue, owner and steal clients call that implementation directly
and connect its selected packet and live counts to the same fleet
actions. A successful theft carries the actual typed value, preserves
stale source credits and drains the destination credits before transfer.
The projected inbox control flow and the linked queue now have a common
sequence contract. Their surrounding lock and reply-construction
boundaries are still assumed.

The constructive clients start with empty linked storage and a fleet
containing the owner and optionally a thief. They carry a fresh typed
packet through admission, local or stolen dispatch, worker arming and
the first result. One client uses an immediate identity future and
allows a request during the running poll. Another disarms before
the first poll, either retaining or withdrawing the observer. Both
preserve the issued serial and recover the sole live charge. These are
concrete schedules complementing the general fleet and interference
proofs. They assume successful production allocation, normally returning
user destruction, and the lock boundaries described above.

## Allocation custody

`boxed_result` uses the shared raw allocation proof, with an embedded
cell and an exclusive payload permission. The packet carries the pointer,
its allocation receipt and its cell permission through actual queue
operations. Only the selected owner extracts the value after arming.
The empty cell stays at its original address until reclamation consumes
the allocation receipt. A control attempts to clear the empty cell again.
This movable identity-future client checks permission transfer, value
delivery and storage reclaim. It models the typed heap owner behind the
separate task. The Rust Box conversion, trait-object erasure, pinned
destructor and reference-counted control block are still external to
this allocation proof.

`boxed_cancel` follows the same allocator and queue through a pre-poll
request. The checked worker plan skips polling. An attached observer
receives the cancellation wake. A withdrawn observer retires without
a wake. The caller receives a single token representing destruction
of the original payload and the empty allocation is reclaimed.

`boxed_pending` additionally borrows the initialized payload for a poll
that returns Pending. An ordinary wake before or after Pending permits
a second poll at the same raw pointer. The projected registration plan
can reuse the same worker waker or replace it and retire the old one.
A request takes the active worker wake on either side of the second
pending transition. The next turn must skip user polling. The
owner then clears the payload, resolves the cancellation, frees the
empty storage and drains the credit.

The runtime counterpart in `tests/worker_cleanup.rs` forces a steal of
an over-aligned `!Unpin` future before its first poll. It compares
the actual address and worker thread at eight polls and at destruction
for Ready and cancellation. The test retains all eight wakers through
destruction, fills the destination again, and checks stale wake and
abort requests cannot reenter the retired body. It runs in the existing
Miri task target. This is dynamic evidence for the pin and destructor
boundary.

### Worker overlap at two callback boundaries

The physical client can join the existing fleet induction at two
distinct cuts. After a concrete owner or thief has claimed a job, the
vacancy callback can admit peers, transfer work or close other lanes.
The successful poll branch requires that the selected worker stays
open and the job remains unrequested through that callback. A request
racing the already started poll can take the wake but cannot take
its result, as exercised by the busy abort test in `tests/spawn.rs`. After the
worker posts its credit, the second history can include requests,
refill or shutdown. The destination must hold some other job by the
time the result is published. The typed payload and the cleared
allocation remain with the original task, even when the replacement
consumes its old capacity. The final result observer takes the original
value exactly once.

These histories describe finite interference. The worker count at the
return cut, the final request flag and the two histories are supplied
as observations. Relating them to arbitrary OS schedules and mapping
Rust destructor unwinding onto ownership events remain separate tasks.

The complementary cancelled-transfer branch joins the same linked
allocation to the actual request, worker-plan and retirement operations.
A witnessed request inside the callback history forbids the first user
poll. A new job already occupying a seat on the source keeps that seat
when the thief releases its own. Both withdrawal and an attached observer
produce one destruction token and leave no allocation. The destination
queue and live count on callback return are supplied as a matching lane
observation. The cancellation tests for transfer in `tests/spawn.rs`
exercise this cut with actual worker threads.

### Constructive refill

`reuse_link` specializes the return window to one worker, a capacity of
one and two distinct serials. It constructs the initial queue and fleet.
The old reservation returns and the replacement enters the same freed
link at index zero before the first observer receives its result. The
observer receives the old input, then the owner pops the replacement
unchanged. The queue still has exactly one allocated cell and one
outstanding seat belonging to that second task. The witness ends at
the second claim. It uses a concrete schedule and constructs the fleet
history. Eventual completion of user code remains an assumption.

### From linked queue progress to a worker claim

The owner, thief and issuer can emit the exact queue edit together with
its fleet action. This permits a bound on the first callback right, not
on the eventual completion of a future. The selected job cannot switch
workers or be admitted again later, even if its original queue cell is
reused. A synchronized trace needs one
entry per linearized edit, including stuttering edits for other lanes,
and enough successful FIFO head removals. The proof assumes such a
trace has been supplied, does not assume a matching grant, and does not
derive OS fairness or callback termination.

### Panic payload delivery during capacity refill

For the separate worker, the poll and settle branches can be checked
with the user's poll and destructor outcomes supplied as inputs.
`terminal_reply.rs` reuses the payload contracts in `panic_payload.rs`
and the actual default-worker cleanup code. The release interval may
admit a replacement before the original reply becomes visible. The
first panic has one destination. Withdrawal before publication returns
it to the worker for disposal. Withdrawal after publication transfers
it to the handle, and otherwise the joiner takes it. A secondary failure
remains separate for isolated disposal. A failed destructor displaces a
successful output, which remains a separate disposal token. Controls
delete the second failure and misroute a worker-owned result.

The wrapper can settle after a completed or panicking poll, or via
pinned drop after a cancellation prevents the next poll. The cancelled
branch checks that the worker plan disallows polling and starts from
the retired claim. A destructor panic then replaces the cancellation
without a second release. The capacity-one test in `tests/spawn.rs`
checks all three paths with immediate seat reuse and a stale waker.

The proof assumes the selected poll or cancellation cut and the stated
registration order. It does not model the internals of Rust unwinding,
arbitrary Drop code or OS scheduling.

`failure_owners` carries two typed allocation receipts through this
path. A successful output displaced by a destructor panic and a pair
of panic payloads have different disposal routes. The proof extracts
the two original values from the correct owners, clears and deallocates
both cells, and preserves the replacement seat. These cells model
ownership. The standard library's boxed panic representation, concrete
destructor execution and the allocator remain trusted.

`pending_cleanup` derives the released claim from an actual worker
registration. The same request before or after Pending selects the
same wake once and leads to the same cleanup cut. Even if the
destructor panics, there is no second wake to retire and no second
capacity return. The regression covers all three result destinations
for each of Ready, a panicking poll and cancellation. It waits for the
replacement to run before reading the parent's wake count.

### Detached results and compact cancellation

The detached caller gives up its result without requesting a stop.
The checked projection uses the two branches of `Handle::detach` and
the `Detached` wake body. With a compact cancellation handle, the
registration retains one relay token. The callback takes the result and
releases the token, or detaching after publication returns the unused
token immediately. In the direct case the worker receives a rejected
result if the caller detached first. An intervening abort may consume
the active wake once. The client clears and frees the unique output
cell in every branch. Arc allocation and eventual callback execution
remain assumptions.

The detached relay regression covers both cancellation handle layouts
on each side of publication. It checks the observer wake count and
destructor thread, then fires the remaining stale signals after a new
task fills the same lane. It keeps a direct handle issued before the
optional relay, so two requests can race the same registration. The
released value's destructor panics in all four cases.

### Public join errors

The terminal proof carries the public error discriminant across the
reply slot. It uses the constructors, predicates and consuming match
from `runtime/join_error.rs`. A cancellation returns the original
error from `try_into_panic`. A panic returns its original payload once.
An unobserved reply retains the payload for disposal without calling the
public extraction method. A control replaces a recovered panic with cancellation.

The owned box and mutex are represented by a typed cell with allocation
and initialization permissions. The client introduces that cell at
the delivery boundary, abstracting the timing of error construction.
It assumes mutex extraction returns the inner value on both clean and
poisoned paths. The proof does not cover downcasting or formatting.

The worker cleanup regression uses a Send-only payload containing
`Cell<usize>` and checks consuming extraction after a capacity refill.
The drop counters distinguish the first failure from the displaced
output or secondary failure.

### Repeated Pending turns

A finite stack describes successful ordinary repolls before the final
abort. Each entry gives the side of Pending where a wake arrives and
either the new registration or an instruction to reuse the active one.
The linked client executes the worker registration steps on every turn.
The ordered retirement tokens followed by the cancellation wake equal
the original registration followed by all replacements. The zero-turn
case retains the direct cancellation contract. The stack describes
a finite run with a stable owner. A stale or lost external notification
and progress of arbitrary user code remain outside this claim.

### Reentrant cancellation on observer replacement

The default worker test retires an observer whose destructor calls
`AbortHandle::abort`, releases a blocked poll and panics. The abort
reacquires the receipt mutex. Returning from the replacement poll
and admitting a follow-up job check that the destructor ran outside
the lock and that its panic stayed isolated. Both direct and compact
handles must signal the replacement exactly once. This is a bounded
regression for the callback boundary assumed by the proofs.

The linked client imports the registration decision, observation and
receipt release from `Handle::poll`. It checks the two lock intervals
and models either completion inside the clone window or a reentrant
abort on retirement. In the first case the caller gets the exact
result and releases its receipt, and the new clone is unused. In the
second case the old observer is retired, the new observer stays
registered and the handle keeps the receipt. Both branches account
for the worker route. A control drops the displaced observer token.
The caller supplies a distinct replacement and the callback outcome.
The check assumes the mutex and waker implementation contracts.

### Whole shutdown cohort

A consuming `BTreeMap` iterator supplies each original key once.
Under that library contract the complete detached batch is checkable
with the existing executable key removal, without assuming FIFO order.
`consume_batch` replays those keys, proving no entry remains and each
wake attempt uses exactly the corresponding original waker. Each yield
reduces the shared shutdown debt by one. A control suppresses the last
attempt. The returned vector is proof instrumentation. The production
loop invokes the callback inline and isolates unwinding before going on.
A wake attempt need not succeed. Arbitrary blocking during callback
execution remains outside the termination argument.

The shutdown integration test fills two workers and registers three
waiters on each of the global and two pinned queues. The first
callback cancels the second submission and panics. The iterator
must still call both the stale observer and the last live one once.
Six unstarted jobs return to their callers with a closed error.
The three withdrawn jobs release their captures during the callbacks.

### Latest observer at release

A stable ticket alone cannot identify which waker was selected. The
map history records the actual waker at registration, so this property
can be checked without a stronger atomic model. For a still-live waiter,
`source_of_wait` derives either its observer at the starting cut or
the last registration before selection. It proves no newer binding
intervenes and the exact entry persists throughout that interval.
`release_check` covers the current map and every earlier selection
after registration, including fallback and close. A control always
attributes a refreshed ticket to its initial observer. The history
assumes the queue lock serializes the recorded edits. It does not
assume delivery of a selected callback.

The corresponding runtime regression blocks a release callback while
it replaces the next ticket's observer, registers a newer ticket, and
optionally removes the original successor. The callback then panics.
Only a surviving successor receives that release. Cancelling the
selected successor passes the signal to the newer ticket. Both shared
and pinned queues are exercised.

### Physical slots at shutdown

The closed-lane proof can use typed moves to normalize the detached
`AdmissionDeque` to a batch before applying the existing arbitrary
destruction order. Every linked extraction moves the original token.
Once the logical sequence is empty, the free list is a duplicate-free
sequence as long as the cell vector. Its index bounds then imply
every cell is free, including holes left by steals. `closed_links`
connects this empty storage to the fleet release and pending drain.
A control suppresses the requested wake after disposal.

This normalization is a proof of ownership at the destruction
boundary. The production code drops the detached Vec directly.
Rust drop glue must visit each occupied field once, and the existing
drain schedule and callback assumptions still apply.

The shutdown regression blocks both workers and places two movable
jobs among six pinned jobs on the first worker. The second worker
steals both jobs. One freed cell is reused before closing the runtime.
The first worker stays blocked until the second lane refuses admission,
so none of the queued payloads begin polling. The test checks one
destructor call per occupied cell, one clean cancellation, and three
distinct cleanup panic payloads returned to their original handles.
One observed job was aborted before dispatch. A fourth panic belongs
to a withdrawn job. Two further panics exercise direct detachment
and a compact abort after detach. In each case the old observer
receives no notification and the payload releases its final marker
without a join.

The returned retirement log is checked entry by entry. Given the
caller's order of removals in the shrinking vector, each entry must
be the corresponding complete packet from the original linked FIFO.
This preserves payload and reservation identity when two jobs have
the same movement policy or output type.

### Unpolled shutdown settlement

For a selected entry of the retirement log we can check the same
`Submitted::settle` choice used by a pinned drop before the first
poll. The client consumes the typed storage token, reclaims its
empty shell, and checks the receipt carries cancellation on a clean
drop or the original payload when destruction unwinds. It pairs
that outcome with the source packet's serial. Prior withdrawal
returns the abandoned result to cleanup. Otherwise a registered parent is
selected exactly once, even after a cancellation request. If the join
has never been polled, the result remains available without issuing
a wake. Direct detachment leaves no observer. Compact detachment selects
the retained relay and consumes its result through the same detached
wake projection as normal completion.

The retirement log already accounts for the reservation. These are
composed ownership projections. Rust drop glue and callback
execution order remain outside this claim. Destruction is supplied as an
outcome, and the typed storage projection applies to movable bodies.

The executable composition `close_to_receipt` begins with the linked
inbox, the original storage permission at a chosen destruction index
and the lane's live count. It calls the closed-fleet drain and then
consumes that packet through `unstarted_result`. The returned serial
is the serial proved by the drain. The live account has no queued
charges left, all physical cells are empty and every other token
remains in the retirement vector in its original relative order.
The witness applies at any one position in a nonempty batch. It
does not impose a concrete destructor order on the Rust implementation.

A control substitutes the preceding token while keeping the original
permission. The call must fail its precondition even though the
substituted index is always in bounds.

### A constructive shutdown trace

The one-job case can be built from the empty fleet. `issue_and_close`
creates a typed allocation, admits it through a production link,
takes the parked worker's wake with the projected stop step and
swaps the linked deque for an empty one. It calls `close_to_receipt`
at the sole position. Both queues finish empty, the live count
returns to zero, and the original serial, body retirement token
and cleanup outcome reach the matching receipt or disposal route.
The physical deque represents the lane's queued jobs. Its detached
view uses the empty queue field of the locked accounting projection.
The proof covers a serialized trace without intervening callbacks.
The storage and destructor assumptions above still apply.

The same ownership claim for an existing lane can be proved without
asking the caller which destructor receives the new packet. In
`append_and_close` the admission decision accepts the fresh serial
after draining previous returns. For every valid destruction order
`locate_tail` identifies the first removal of the current tail.
Until then earlier removals move the appended packet one place to
the left. The linked drain and receipt proof consume this packet.
The caller receives the other tokens and a live count reduced by
the old queued jobs and the preceding returns. This includes lanes
with free slots and nonempty owner-local work, provided the initial
representation holds and neither a dispatcher nor another producer
intervenes between admission and closure.

A control returns position zero after scanning all earlier positions.
That index is still in bounds, but may point at an older packet. The
tail identity postcondition must reject the substitution.

### Group withdrawal on two workers

Group destruction and arbitrary child destructors rely on Rust unwind
and collection behavior. The integration test abandons a borrowed
`join_next`, drops the group with one running and one queued child
per worker, and releases the two running polls. One poll returns an
output and one returns Pending. All four cleanup callbacks panic.
The test checks one disposal per child, no initial poll of either
queued job and no notification of the retired listener. It then
replays the escaped worker wakers after a refill and cancels both
new tasks. These checks exercise callback boundaries outside Verus.

### Reentrant drains during destruction

The sparse shutdown regression calls `Spawner::outstanding_on` from
every destructor, including those that panic. Each call locks the
inbox and drains earlier returns. Before the current token releases
its capacity, the worker must report exactly the number of remaining
occupants including that token. After shutdown the final query must
report zero. This checks the intervening drain schedule against the
runtime without assuming which packet is destroyed first.

The companion worker cleanup regression closes a lane with one
already pending task, one blocked poll and one unstarted task.
The blocked poll completes after closure. The pending task's
destructor observes two charges and the queued task's destructor
observes one. A retained waker and weak cancellation handle outlive
both tasks. They cannot restore a charge after the final drain.
This tests the executor-before-owner drop order that the isolated
batch proof takes as its starting boundary.

The valid-shard branch of `Spawner::outstanding_on` is projected into
both the intervening reads and the final count. The source check
requires locking the selected inbox, draining returns and then reading
its live field. The client proves the reported value is the post-drain
count and no other inbox field changes. A control replaces the answer
with zero while retaining the drain. This check assumes a valid worker
index, mutex acquisition and successful completion of the query.

### Group disposal tokens

The two-worker cleanup argument can be checked for an arbitrary
sequence of child withdrawal cuts. The caller supplies the order in
which Rust visits the children and each worker's eventual result if it
has not finished yet. `group_drop::retire_members` runs the shared
withdrawal and resolution operations. A finished result belongs to the
displaced slot. A later result is returned to the worker for disposal.
The moved tokens preserve the original cancellation route, observer,
result and job identity at each position.

The proof projects exactly the still-held jobs onto the existing
two-worker cleanup rule. Withdrawing a handle does not return its
worker charge. The final live-count relation applies after those
workers discharge their reservations. The proof assumes mutex
serialization, collection drop behavior and progress of workers and
callbacks. A control drops a late result at the withdrawal boundary.

### Conditional progress after group withdrawal

The temporal client in `verus-async/temporal/group.rs` starts with the
reservation set computed from the withdrawal log and the two worker inboxes.
Each service step releases one outstanding job on its current owner. The proof
preserves the exact final held and queued sets under arbitrary release order.
Under weak fairness of this service action the live counts eventually fall by
the number of distinct selected jobs still held. A negative control keeps a
released job in the obligation set and fails the rank check.

The executable client `withdraw_and_drain` carries the original deque's
membership through `retire_members` into the temporal guarantee. The workers
may claim or steal queued children between releases. Either action preserves
the amount owed and the exact cleaned inboxes. Only the current owner can
return a transferred charge.

This fixed cohort assumes that unrelated work stutters on the projection.
Either worker can close between steps. The close flag stays set, prevents
further claims and steals on that worker and preserves all charges until
disposal. The theorem excludes readmission, OS scheduling, destructor
termination and the mapping of physical handles to job identities.

### Abandoning a partially collected group

The shared vector and withdrawal operations can be composed at a suspended
`join_all`. In `abandon_join_all` the completed prefix goes to a total
disposal callback, and the remaining handles yield the tokens described above.
The proof filters both parts by reservations still held. Both default worker
layouts return the reservation before publishing a result, so the completed
prefix contributes no charge. A control incorrectly returns the prefix to
an absent caller and breaks the disposal log assertion.

The one-worker regression
`abandoning_join_all_releases_only_the_busy_and_unstarted_charges` pauses
a busy poll, reuses the completed child's seat, then cancels the wait. Each
destructor queries capacity and panics. The collected output observes both
outstanding jobs, the abandoned late output observes only the unstarted job,
and that future observes its own reservation until its destructor finishes.

The executable client `cancel_after_prefix` derives both portions from a
single deque. It models `front_mut()?` on a nonempty deque by mutable index
zero. For each successful wait it observes a finished slot, checks that it is
taken and runs the production handle removal. The resulting values and the
remaining children partition the input by position. Their filtered union
preserves the original set of outstanding jobs.

The caller supplies a snapshot with each completed slot at its observation
cut, the number of completed waits and the remaining slots at abandonment.
This assumes the async state machine runs both cleanups on cancellation
and isolates unwinding user code. It does not verify compiler-generated
drop glue or impose an order on concurrent callbacks.

### Borrowed observer retirement

For a newly installed parent observer, `abandon_pending` checks all three
possible positions of worker resolution relative to unregister and final
withdrawal. Early resolution owns the observer for notification. Otherwise
unregister returns it to the dropping caller. A result arriving in the gap
belongs to the finished slot, while a later result returns to the worker.
The proof executes `observe`, `unregister`, `resolve_pair` and `withdraw_pair`.
It assumes serialized actions, a successful observer clone and a supplied
worker result. A control leaves the borrowed observer installed.

The regression `worker_finishes_during_borrowed_group_observer_drop` blocks
the owner until the registered waker is destroyed. The destructor waits
for a second job on the same worker to witness publication before returning.
The abandoned output must then be disposed of by the group caller. This also
checks that no receipt mutex is held across observer destruction.

### Reentrant cancellation of a group admission

The selected-ticket argument gives the successor a retry, without reserving
the free seat. In `cancelled_group_admission_can_refill_before_the_forwarded_retry`
the destructor of a never-polled group submission takes the seat itself.
The successor sees Full on its forwarded retry, keeps the same future and
receives another notification after the replacement is cancelled. The
existing child stays in the group until explicitly aborted and joined.
This checks one controlled order of user destructor reentry, outside the
scope of the serialized admission proofs.

The executable projection `forwarded_refill` composes this order for one
open lane with one spare slot. It runs ticket removal, minimum-key selection,
a competing submission and two retry attempts with the replacement's
dispatch between them. The failed attempt keeps the same pending future.
The successful attempt publishes it exactly once, leaving the original
unrelated registrations unchanged. The check assumes the competing task
returns its single credit, the corresponding notifications run normally and
no other claimant intervenes. A control omits the final credit drain input
and breaks the acceptance check.

The existing `future-cuts.py` drift checks pin the successful wait, handle
removal, immediate append into the collected vector and its handoff to
the caller. They also pin creation of the borrowed wait guard and the
unregister statement before the observer destructor. Three mutations
remove the append, guard creation or unregister call. These textual
checks protect the projection and leave async lowering trusted.

### Repeated group cancellation

The per-member request uses the shared `disarm` operation, so its return
value and the fields left in the deque can be checked. `request_all`
projects the traversal onto mutable indices, logging a possible worker
wake at each position. `repeated_requests` immediately repeats the pass
and proves the second pass owes no wake while all results and observers
remain available for withdrawal. Source controls pin iteration, receipt
dispatch, disarming before wake, and the method that performs the wake.

These passes assume a supplied receipt cut for each position and no
intervening receipt edits between the two passes. Callback execution,
weak upgrades, mutex acquisition and actual delivery remain trusted.

### Interleavings around an armed poll

The existing fleet transition relation can project a running child onto
three facts. A request disarms the worker, a wake records a notification
and Pending ends the user poll. `poll_prefix` follows any finite history
of such actions interleaved with valid actions of other jobs, including
other admissions, transfers, completions and owner closure. The model
distinguishes an issued request from delivery of a wake.

`interrupted_poll` uses the actual disarm operation at the first request.
When both a wake and Pending have occurred, the current owner still holds
the aborted job with exactly one enqueue obligation. A mutation forgets
an earlier wake at Pending. The interval stops before queue publication
or release. It assumes a valid projection, an armed receipt and actual
wake delivery. The final wake can also come from a stale waker.

The same interval now feeds `finish_interrupted`. The owner publishes and
claims the cancellation ticket without permission for a second user poll,
posts and drains one release, then resolves the join receipt. Its queue is
unchanged. All other jobs and lanes retain their records, including when no
other lane exists. With an attached observer the cancellation identity is
published to that observer. With a withdrawn observer the caller retains
the observer and the worker receives the undelivered result.

When closure wins, direct invalidation of the unissued retry and a claim
followed by release produce exactly the same fleet state. The final receipt
step proves a single payload destruction and write in the rights model.
If the observer withdrew, the worker consumes the rejected result.
Otherwise a single receipt remains available.

The last segment retains both atomic permissions across publication and
the following count query. It permits any prior count of deferred credits
consistent with the lane. The exact FIFO has no duplicate identities and
excludes the local job. Its cardinality is therefore strictly smaller than
the held set, which proves there is space to post one more credit without
overflow. The query drains all prior returns plus this one and reports the
resulting live count. The wake decision matches the prior armed bit.

This segment assumes no concurrent lane edits between final retirement
and accounting, and successful payload destruction. A returned payload
represents the destruction token.
It does not certify the Rust destructor itself.

The two-worker regression
`closing_between_abort_and_pending_retires_the_armed_poll_once` interleaves
a blocked poll with repeated aborts, escaped wakes and independent jobs
on the other owner. A denied waiting submission witnesses closure before
the poll resumes. Both attached and withdrawn runs check a single poll,
one owner-local destructor and zero outstanding tasks after shutdown.

The post-transfer close and Ready-versus-abort clients also carry the
incoming count and wake flag through the final publication and query.
Their count equations subtract precisely the prior credits plus one.
The interrupted settlement additionally relates the final physical
receipt slot to the final consumption rights. This is a serial account
of the atomic effects, with no intervening scan or registration.

The unstarted cancellation projection now posts the carried credit at
the actual reservation drop inside `Submitted::settle`, before resolving
the slot. Its transfer client preserves prior deferred returns and the armed
bit through that point. The pinned-turn and linked installation clients
supply fresh empty windows. The negative control skips its final drain and fails the check
that the returned atomic permission describes an empty counter.

### Allocation ownership through an interrupted poll

`boxed_poll_history` uses the same settlement client after an actual linked
offer and local claim or steal. It borrows the initialized cell at Begin,
retains its cell and allocation permissions across the supplied interleaving,
and checks the disarmed worker plan before clearing the original address.
Only the vacant cell reaches reclamation. The output ties the same job ID,
observer disposition, worker wake, count query and final receipt rights to
the supplied history. A mutation discards the selected wake between the
request and settlement.

The executable witness uses a movable typed allocation. It assumes the
mapping from the erased runtime task and Rust pinning to these permissions,
well-formed fleet steps during the poll and successful destruction. The
other lanes are represented by the supplied history at the final lock cut.

Before the interrupted poll, `repeated_reads` accepts any finite sequence
of ordinary repolls. Each wake may arrive before or after Pending. Each
turn borrows the same initialized cell and either keeps the registration
or replaces it, moving the displaced wake into the matching log entry.
The final cancellation takes the last installed wake. These ordinary
turns assume no competing fleet edits and continued service. Arbitrary
other-job interleavings apply to the final interruption interval.

The Ready path in `boxed_overlap` now uses the same replacement log.
A final abort can precede release or arrive during a refill, when another
job already holds the returned capacity. The requester or the resolver
takes the last route, while each earlier replaced route has its own log
entry. The initial borrow and every repeated borrow read the same value.

### Stale wake during refill

The release interval permits the old worker signal to arrive any number
of times while other jobs claim its capacity. The first wake can change
Running to Notified. Further wakes leave that state unchanged. The result
therefore resolves from the actual final polling rights, with no new ticket
or claim on the replacement. The single-cell linked witness issues two
wakes after reusing index zero, and the busy abort regression now replays
the old waker synchronously inside the release callback.

This check assumes a serialized fleet history for the interval after the
credit is returned and before result publication. Receipt locking, physical
waker dispatch and the mapping of stale routes to job identities are still
external obligations.

The same witness claims the replacement after the old receipt has been
consumed. `complete_after_refill` checks Ready from either Running or
Notified, cleanup and result consumption. Each preserves every worker and
the replacement's record. The boxed path connects both receipt reads to
these rights, including the second read after the old value is taken.
This witness orders cleanup before observation. It covers one legal order.

### Synchronous consumption

`reuse_link` now exercises the other order. The old join observes the
result before Ready and cleanup. The three legal actions reach the same
fleet as cleanup followed by observation. In the runtime test
`busy_abort_and_stale_wakes_consume_join_inside_publication`, a join
callback refills the worker, polls the completed task and fires the old
wake and abort handles again before returning. A subsequent offer must
still find the lane full. This test covers actual callback reentry. The
proof treats delivery and locking as caller obligations.

The submitted task client uses this wake history for withdrawal, normal
delivery, failed cleanup and cancellation. A stale wake leaves a retired
ticket unchanged. Only a still-running poll may acquire Notified rights.
The existing delivery mutation exercises worker disposal when the handle
withdraws before resolution.

### Detached lifetime

`detached_lifetime` connects detached disposal to a release interval
and an arbitrary suffix of legal actions. The witness covers an early
detach with or without a request before publication and a late detach
without a prior request. The request flag in the history determines who
obtains the worker route. Disposing the payload leaves the replacement
and capacity ledger unchanged. Later requests or stale wakes cannot make
the retired identity admissible or held again. A mutation drops the
request when detaching, which would give the resolver the wrong route.
The proof assumes callback delivery and a stable job identity across
the supplied histories.

### Receipt ownership after observer replacement

The clone race is checkable at the two existing receipt cuts. The actual
clone and callback bodies can run arbitrary code, so a check of the
whole critical section under those callbacks would require additional
contracts. `replacement_receipt` follows the two orders from the
registration probe through receipt release, a second withdrawal and
deallocation of the same typed result cell. Completion inside the clone
window signals the old observer and retires the unused clone. On the
other path retiring the old observer requests cancellation. Reusing the
same replacement needs no new clone, and a successful running poll
notifies that replacement. Swapping the signalled and retired roles
must fail verification.

### Running the negative checks

Run `RITSU_VACANCY_JOBS=2 python3 scripts/vacancy-proof.py` to run two
negative checks at a time after the two successful verification passes.
Each verifier gets a private directory and the same crate name. Both
workers share immutable source strings and construct their own mutated
input when ready. Diagnostics print in the original order. The default
is one because the repository runner already parallelizes proof roots.
Larger values are rejected to bound simultaneous verifier processes.

### Repeated reentrant callback failures

The map operations and the failure cursor are checkable for an entire
release cohort when every failing callback immediately rearms its own
ticket. `failed_cohort` uses the projected `retry_release` and `register`
edits on one map. It logs the original observers in order and proves
that each rearmed route remains parked. The first returning callback,
when supplied, takes exactly its original observer. Dropping that
observer from the returned pair must fail verification. The failure
count is bounded by the original ticket ceiling minus the initial
cursor. Range minima and callback outcomes remain inputs. The separate
single-step proof permits a callback to add a new ticket as well.

`failed_release_observes_each_rearmed_ticket_once_in_order` exercises
three consecutive failures in both admission queues. A fourth callback
receives the signal. Dropping that waiter passes the retry opportunity
back to the three rearmed tickets in their original order.

A Loom model adds a competing release while the first failed callback
rearms. The second ticket must be selected. Depending on whether the
other release sees the new binding, either the first ticket's replacement
or the third ticket receives the remaining notification. This checks
selection without assuming that a later scan wins a slot.

### Direct registration and withdrawal

The map edits can use ordinary Rust functions with Verus contracts. Lock
acquisition, fences, panic isolation and callback execution need separate
models or tests. `runtime/vacancy_map.rs` now supplies the exact production
edits to the vacancy proof. The wrapper proves the map invariant and the
ticket bounds. It starts with a valid key or enough space for one more
ticket. Registering preserves an existing ticket and returns its prior
observer. Removing a missing ticket transfers the wake obligation. The
controls change the production bodies to forget the ticket, suppress
the transfer or skip the shutdown swap. The surrounding source checks
retain the lock, fence and callback ordering. Loom compiles the same
functions with the real queue. The positive root loads the source by
path. Only the negative controls edit a private copy.

### From production map edits to fair service

The temporal vacancy client can check the initial rank directly.
`shutdown_snapshot` executes the shared map swap and uses its returned
keys for the fair shutdown theorem. Each key contributes two obligations,
one dispatch and one scan or cancellation. `leave` executes the shared
withdrawal and uses the map length and returned forwarding decision.
With a release in progress, a missing key represents the selected waiter.
Its cancellation transfers the outstanding retry without changing the
number parked. Removing a parked waiter reduces that number by one.

These are conditional progress statements. The model must follow the
fixed-cohort transition relation and serve enabled work fairly. The
withdrawal argument assumes the ticket is live and treats closure in
the separate shutdown model. Lock acquisition, callback execution and
eventual rescheduling remain external.

### Mutex retry and the publication fence

The locked scheduler has a pending credit count. Its values need no
seven-bit bound. `locked_scan` projects just zero versus positive onto
the existing fence proof and runs the checked admission attempt. A
Pending result leaves the original future untouched and implies the
retry drained zero credits. Given a concurrent return, a later drain
to zero, a prior notification or an offer to this or an older ticket
must account for that retry opportunity. A control drops the chosen
observer. Accepted and closed attempts retain the original ownership
contracts. Only a pending attempt is paired with the release check.

The client requires a count history, its observed read indices and the
existing order constraints on the two fences. It does not derive those
constraints from compiler lowering or prove that a notified task runs.

### Which waiter count can a release see?

An iRC11 client can reconstruct the source of a Relaxed count read
from an arbitrary finite history of serialized map edits. The writer
must observe its predecessor's timestamp and store the size of its
map. `vacancy_hint.rs` uses the load timestamp to recover an exact
historical map and message, even if several maps have the same size.
No density assumption is made about store timestamps. A zero count
means that the map was empty at the source of that read.

Without a known ordering edge the load may see an edit older than
the immediately preceding one. A control requiring one of the last
two edits must fail verification. If the reader already sees a known
timestamp, that timestamp gives a lower bound on the source index.
This result does not establish the order of the enclosing SeqCst
fences or prove that queue locks transfer the expected thread view.

The pinned weak-memory verifier lacks the standard verifier's BTreeMap
invariant. Both tools execute the same production ticket assignment.
The standard verifier checks the insertion, removal and shutdown swap.
The weak client assumes the resulting map edits and checks the load
against their Relaxed count publications. For a zero sample after
registration, either its source predates registration or the client
identifies the last removal of this ticket up to the sampled empty map.
An uninterrupted binding rules out the second case. A control assumes
that every zero is stale even after a removal and must fail.

### Crossing the pending count and waiter count

The iRC11 return client exposes the load timestamp from the same
Acquire read used by the drain path. Starting from zero, an arbitrary
finite burst of producers runs the worker's pending increment and gate
exchange. A separate reader samples the count. Every timestamp records
the exact cumulative number posted. There is no intervening drain in this
witness. `scan_after_registration` combines the timestamp of any chosen
publication with a Relaxed zero observation while a waiter stays
registered. If both histories satisfy the ordering constraints of the
enclosing fences, the credit read includes at least that publication
and its predecessors. Later credits may also be visible. The control
removes one constraint and must fail. The two histories are separate
projections. The common fence relation remains an explicit assumption.

The admission witness records the timestamp from the production drain's
own acquire load. A positive sample causes the exchange to collect every
return in the burst. An initially full inbox then executes `admit_live`
exactly once and retains all unrelated credits. A second variant checks
that even with a preliminary positive read, coherence excludes an older
zero on recheck. Neither path allows another drain between publication
and the exchange. The proof ends before constructing the new submission
or notifying the worker.

The Loom regression `a_return_burst_cannot_miss_both_registration_and_drain`
compiles the actual return counter and both vacancy queues together. It
races two successive publications from one worker with one registration
and a drain, once per queue. The drain must collect a credit or the waiter
must receive its wake. After the publisher joins, a final drain collects
every outstanding credit and close resolves any retained registration once.

The return counter may already have been reused. Before the final burst,
each earlier full inbox takes one return through the production scan,
including the delayed arm and recheck path. A successful drain records
its exchange timestamp in the serial inbox holder's view. Later
publications preserve that lower bound, so neither an old positive count
nor a stale zero from before the last exchange can satisfy a load. This
uses one holder view. Transfer between different holders still depends
on synchronization through the inbox mutex.

The weak client and the locked fleet share `credited_cut` in
`proofs/returns.rs`. A successful registration scan supplies the eligible
timestamp, positive sample, full exchange count and post-admission live
count. `refill_service` takes that cut with the physically full inbox and
its matching fleet representation. It derives headroom, executes the
locked submission projection and returns the same live count together
with the exact join serial and worker wake. A legal lane history with at
least one capacity's worth of head claims then contains a grant for that
job. This remains a conditional service result. The two Verus builds
share the predicate, while matching the projected histories and supplying
enough service are explicit obligations. A weak control skips charging
the newly admitted task when some old tasks survive.

For an empty physical queue, `refill_head` takes the worker's next
dispatch directly, assuming no competing edit between lock acquisitions.
The lane need not be empty of live jobs. The exact body, serial and
movement policy survive the round trip. The prior owner wake goes to
the submitter and the dispatch installs its replacement. `refill_ready`
then arms the worker and follows a Ready poll with or without a racing
abort through join consumption. The replacement returns its credit once
and the final live count equals capacity minus the original return burst.
This cut passes the body out for disposal and takes the successful poll
value as input. User code, unwinding and callback interference remain
outside this uninterrupted witness.

`refill_cancel` uses the same dispatch and begin steps for Pending. An
abort on either side of suspension takes the replacement's worker wake
and reaches the same cancellation turn. The proof returns the exact
body and registration, accounts for the release and distinguishes
withdrawal from a retained observer. A control loses that worker wake
while keeping the capacity calculation intact.

`linked_refill` runs issuance and removal against a previously used
`AdmissionDeque` with any nonempty free chain. After owner dispatch the
same chain is available, including its first index, with no growth in
cell count. `boxed_refill` sends a typed allocation and cell permission
through this route. It reads the active body, resolves interruption and
withdrawal, reclaims the same emptied allocation, and reestablishes
the lane relation for the surviving jobs. The allocation witness uses
the checked `RawBox` adapter. Pinning and the production allocator remain
separate. A control substitutes the old saturated live count after
reclamation and must fail.

`counter_prefix` proves the per-worker count equation at every cut of
an arbitrary legal fleet history. The physical count equals live jobs
plus undrained returns. Admission and inbound transfer require room
after draining. A transfer removes a unit immediately at its source,
and only the current owner posts a deferred return at release. The
induction allows scans to collect a prefix of pending returns and
allows other workers to act between any two updates. It assumes the
physical count deltas and drain amounts, without requiring count
agreement at each later cut. `cancel_after_history` uses the derived
equation at an empty queue with a saturated physical count, admits a
replacement and shows that cancellation restores the pre-admission
logical live count. Matching a complete run of the Rust worker to such
a history remains open.

The executable projections for admission, dispatch, both ends of a
steal, and release after Ready, interruption or close establish
`counter_step`. The release cases can drain the newly posted credit in
the same cut. `append_admission` extends an arbitrary legal history with
the submission's actual queue, wake and live-count result. This closes
the admission step without assuming its resulting count, while the
prior history and its correspondence to the locked lane remain inputs.

`append_steal` extends both counter histories with a single install
event and the selected packet. The destination collects its pending
returns, while the source retains its stale count. `append_return`
uses the return publication itself to extend the current owner's
history. `close_held_history` applies the worker stop projection,
publishes the credit of a held task and drains it through the worker
count query. It tracks the old waiter, the gate notification and the
surviving queue through that operation. The final query uses the
isolated atomic window where no further producer intervenes.

`steal_then_close` composes these operations when a successful transfer
triggers an immediate stop before the first poll. It returns the exact
packet and destination wake, cancels the new charge at the destination,
and keeps the source's unrelated pending credits intact. Independent
edits between transfer and close require the longer history premises.
The controls reject posting to the original home after a steal and
reporting the source's live count for a query on the destination.

`append_callback_close` permits arbitrary intervening fleet events
during a held transfer, including a stop at any cut and requests for
the transferred job. The concurrent steps must preserve its exclusive
callback ownership. `boxed_callback_close` connects the typed
allocation's physical steal to that history and the destination
counter. Retirement preserves the source as it stands at callback
return, including any subsequent refill. It returns the unstarted body
for disposal and consumes the empty storage permission.

`counted_interrupt` continues an arbitrary legal poll and counter
history across worker disarm, cancellation, release and settlement.
The queue ticket, claim and reply edits preserve both counters. Only
the release spends the owner's charge. If the observer withdrew, the
additional consume transition has no counter effect. Both continuations
expose the resulting history and the exact physical live count.

`counted_refill_join` covers a receipt that is published after a
replacement already holds a reservation. The real resolution and
observation steps carry the worker wake, observer and payload to their
destinations. Publication, Ready, cleanup and consumption extend the
history by four events and preserve both counts and the replacement.

`counted_overlap` uses the typed ownership and repoll witness. Its live
snapshot is the count immediately after the original release. The final
counts instead come from the history of any intervening admissions,
transfers and returns. Completing the old receipt preserves those counts.

`execute_counter` executes the production transfer, admission, return
publication and conditional drain operations for one projected worker
event. It derives the arithmetic preconditions from the previous lane
count and fleet permission. `replay_counter` then extends a prior
history with the observed live count and exchange amount, returning the
actual pending permission and notification. The event classification
and peer availability are inputs. This is the serial SC client of the
handshake. Concurrent weak publication still uses the iRC11 client.

`replay_pair` applies one counter operation against both workers and
extends both histories with exactly the same event. `replay_turn` allows
either orientation and accounts for a gate notification without
rearming a consumed flag. The two pending permissions remain distinct.

`window_from_boot` starts with two empty lanes and two independent pending
words. `replay_fleet` executes a finite sequence of routed events of any
length. Each prefix preserves both counters and the number of outstanding
plus consumed gate flags. A closing drain on both workers leaves exactly
the abstract survivor counts. The control discards a right-hand notification
and must fail the flag balance. The caller supplies a legal fleet history
and scan points between re-arms. `domain_at` proves worker membership
never changes. `route_pair` constructs one concrete sequence of counter
operations for every such history from boot, including steals to either worker. No additional routing
feasibility premise remains. Concurrent publication and scan visibility
remain separate weak-memory and Loom checks.

### Indexed worker counter replay

The larger fleet starts with `open_book`, one synchronized counter trace
per worker and zero initial debt. `step_ledger` executes the two locked
lanes of an event, including any incoming transfer, and extends every
other worker's history with that same event. For each untouched worker,
`quiet_lane` preserves both physical counts. `balanced_at` recovers
the exact live versus pending relation at any lane after each step.
The proof accepts an arbitrary worker set. The caller still provides
the lock pair, the two pending permissions and the event classification.

`replay_indexed` creates a vector of physical SC pending permissions,
one per worker. It replays any finite enabled history from an empty
indexed fleet with two or more workers. The vector checks out two lanes
for a transfer. An unrelated peer serves as an unchanged witness for a
single-lane action. `assign_history` constructs this assignment from
worker identities and ownership at the current cut, so the choice of a
peer does not restrict the legal histories. The replay restores each
permission, returns a notification bit for each event and checks the
capacity and pending debt of every worker at the final cut. This client
executes the serialized counter operations. Mutex linearization, matching
a production event to the model and host scheduling remain premises.

For each lane, `gate_history` characterizes the event-by-event result.
An initially armed flag requires a signal on the first release to its
worker and none on later releases until a re-arm. Draining an earlier
return or transferring a task preserves the untouched flags. A control
writes the source count back to the destination to check lane identity.

`recheck_lane` applies the production `scan_returns!` gate to an indexed
worker in a serialized scan. It admits a search exactly when that worker
has logical space. Saturation arms the gate. A non-full physical count
preserves both pending returns and a previously set flag. The next
history window starts with the same abstract fleet, updated physical
counts and the same pending permissions. A control replaces the arm
with a reset. The iRC11 and Loom cases address racing publishers.

The empty-queue projection of `dispatch` takes the same production prefix
as the nonempty claim. `dispatch_empty` distinguishes closure, no local
slot, fixed placement, saturation and an eligible search. `empty_owner`
connects the waiting registration and directory update to the live worker
count. A full owner retains the correct waiter with no pending credits
and an armed gate. An eligible owner advertises idleness before the
search. The control suppresses this advertisement.

`register_empty` carries the gate from the empty dispatch into the next
indexed history. With no queued packet a saturated lane cannot lose a
charge to a thief. `waiting_prefix` proves that any prefix without a
signal to this lane is still saturated and has no packet to steal.
Thus a later capacity opening requires a signal to the exact waiting
worker. This does not assume callbacks are prompt or polls terminate.

`parked_window` runs that empty registration and the subsequent indexed
schedule with the same pending words. If capacity opens at any cut, even
if a refill hides it later, there is an earlier release with a positive
signal for the registered owner. `exact_delivery` proves uniqueness
across the complete window and uses the releasing job's current owner,
which can differ from its admission lane. This is a notification owed
to the registered worker. Taking the actual waiter and running its
callback are separate operations that can race shutdown.

`parked_shutdown` finds the physical signal for the current owner and
passes the exact selected registration to the projected reservation
and close lock bodies. Both acquisition orders select it once and
leave the waiter slot empty. The contender that reaches the lock second
cannot take the waiter again. This two-contender client assumes no
third operation takes or replaces the registration between dispatch
and the race. It returns the callback to invoke after unlocking.
The Loom case adds a racing admission that may drain the credit first,
claim the waiter and leave a replacement reservation to reclaim.

`parked_contention` lifts the two-contender restriction. The caller
supplies the lock order up to the credited release. Successful admission,
an idle-peer notification, a previous release or shutdown may take the
slot first. `arbitrate` checks that the first effective contender gets
the exact registered value and all later takes see an empty slot.
An idle-peer probe stops only when it takes a waiter. The control
continues searching after a successful peer take. The projection covers
one registration interval and ends before the owner registers again.

The production regression `repeated_returns_route_both_saturated_thieves_to_the_blocked_owner`
alternates two saturated thieves over four paired transfers. Each abort
frees one lane. The first poll checks the new owner's thread identity,
including after a stale abort. The victim remains blocked throughout.

`service_parked` projects the root callback assignment from
`Queue::wake_by_ref` and the locked update from `Queue::update`. It
uses the actual `announce`, `recheck` and `choose` helpers. Once the
callback runs, the next owner turn selects the root even with queued
tasks and a missed probe hint. A parked owner owes an interrupt. The
client assumes the waker identifies the worker queue, the lock order
matches the observed contenders, the callback runs, and the owner
resumes. The control replaces the root publication with a reset.

`root_turn` now calls the production `next_turn` over a typed ready
deque. A root dispatch leaves that deque intact. While root polls keep
returning Pending, `recurring_root` allows a new tail enqueue and a
root re-wake each turn. An older task signal at position `i` is removed
within `i + 1` turns. This bounds dequeue, including stale signals.
It assumes no other consumer removes entries between the modeled
turns. The control makes the post-poll step obey the ready root again
and loses peer service.

`take_due` projects the actual slot check and calls `take_job` on
the selected entry. A stale signal leaves the replacement in place.
For a live, authorized task `selected_body` couples this dequeue to the
registration and Begin transition. It moves exactly the matching
future out of its slot, preserves the reservation counts and yields one
poll permission. The serial stands for the signal allocation identity
checked by `Arc::ptr_eq`. The caller establishes this relation at
dispatch and supplies the active task's queued rights at that cut.
The controls skip identity validation and let a ready root suppress
the scheduled peer.

`pending_round` uses the executable lifecycle harness with the existing
fleet enums. The operation bodies are unchanged. It composes a bounded
FIFO dequeue, identity check, Begin and registration, any number of
same-signal wakes during the poll, Pending and lease release. With an
active owner and no cancellation during the poll, zero wakes leave
the body idle and positive counts append one signal. The exact typed
body returns to its slot. Neither the free list nor live counts change.
The control suppresses publication after an enqueue decision. The
cancelling branch of `finish_service` yields the uninstalled body for
destruction. It does not release the index before that destructor.

### Abort and cleanup through the ready deque

`cancel_and_repoll` starts at an authorized poll that will return
Pending. The remote abort takes the registration on either side of
Pending and delivers a Wake to the local signal. Both orders restore
the same body in the registry, retain the lease and enqueue exactly
one cleanup turn behind the existing FIFO. A control loses the wake
after Pending.

`cleanup_turn` dequeues the matching slot after service of those older
entries. It connects the local executor's Begin and Ready around the
disarmed remote poll with the existing cancellation receipt and physical
pending return. No second user poll is authorized. The returned credit,
withdrawn or delivered result and single destruction right all belong
to the same trace. The disarmed poll returns Ready without entering
user code. The local lease returns its index and the signal retires
before the submitted wrapper drops. The old body and its credit stay
independent of that free index. The typed retirement value still
stands for the destructor boundary. A control suppresses lease release.
The replay assumes matching live signal identity, a returning user poll
and callbacks, no intervening shutdown, and continued owner turns.

### Reusing the local index during retirement

`boxed_abort_reuse` reads the active payload, runs both possible
abort orderings through the common `claim_cleanup` path and checks
that its allocation address is unchanged. A nested install pops the
released index while the old reservation still exists. A late signal
from the old occupant leaves its replacement in place. Disposal of
the old allocation consumes its own empty-cell permission. The new
resident retains both its payload and its allocation permission.
Controls force a mismatched claim and an extraction using the
replacement value. This models movable storage and a distinct signal tag,
with a callback that does not alter the remote lane. Pin-preserving
destruction and Arc identity remain adapter obligations.

### Local registry reservation

Feasibility: Verus can check the Vec pop, growth and numeric choice
in the production method. A caller can establish that every free
index is in bounds and empty and that the list has no duplicates.
An empty slot may be under a poll lease and thus need not be free.
RefCell exclusion and unwinding across arbitrary callbacks remain
outside this sequential cut.

`Registry::reserve` delegates to `dispatch_steps::reserve_index`.
`reserve_vacant` checks exclusion from the remaining free list
and preservation of that invariant for either reuse or growth.
`reuse_lease` checks the two operations together on a complete
registry, including all unrelated slots. A control returns an
out-of-bounds index when the free list has a reusable entry.

### Installing local and remote bodies

Feasibility: reservation already proves vacancy. Checking installation,
ready publication and owner dispatch is possible with the same storage
and FIFO contracts. Signal identity and recovery after allocator failure
remain outside this cut.

Both local spawn and remote admission call `install_job` before
unlocking and queuing the signal. `install_active` checks exact
installation and FIFO insertion. `admit_to_poll` follows the chosen
job through the owner's first poll authorization. Every unrelated
registry entry is preserved. The witness allows intervening turns
and tail arrivals at the ready deque, with unrelated registry
entries held fixed. A mutation discards the body during installation.
The witness ends at authorization of the first poll. It makes no
assumption about which worker handles a subsequent wake.

### Admission inside a local poll

Feasibility: the same owner can enqueue nested work while a slot is
under a poll lease. Vec and VecDeque contracts can show that every
nonfree position, including an empty leased position, is protected
during those insertions. This cut leaves callback termination and
signal identity with the caller. It ends before another owner can
resume the task.

`install_active` preserves every previously occupied or leased
position. `nested_offers` composes this frame through any finite
sequence of nested admissions, preserving the existing FIFO prefix
and every offered serial in order. `finish_with_offers` then places
a deferred self-wake after the nested arrivals. Cancellation yields
the uninstalled body without exposing the still-held index.
A negative control omits an admission.

Each nested FIFO entry now names a different occupied slot with
its exact future and serial. This excludes duplicate ownership of
an index even when two submissions contain equal payloads. The
parent's Pending or cancellation transition preserves every nested
resident. A second control substitutes a different serial for the
installed job while leaving its queued signal unchanged.

`select_arrival` uses a receipt to recover the exact nested body,
arms its control, and derives the single polling right from the
queue ticket. The empty leased slot stays unavailable and the
remaining receipts still name their own bodies. This cut assumes
the selected receipt is still queued at the start of service.
Earlier FIFO entries contribute to the service bound, without
modeling their callbacks as part of this cut. A control clears the
newly armed observer before handing out the poll right.

### Shutdown across a worker callback

The worker can return Pending and spend the shutdown interval inside
an I/O callback. The local driver must repoll the root before giving
a ready local job another turn when service observes close. The
projection uses the actual loop guard, the worker close predicate,
and the first locked dispatch branch. A mutation bypasses the repoll.
`detach_after_root_stop` then composes the stopped decision with owner
queue detachment and the existing permutation proof of retirement.
The exact typed payload log and pending return count account for
every still-queued job. The proof takes the closed inbox at owner
cleanup as its input. Close remains set, intervening local cleanup
contributes to the supplied count, and destructor calls and lock
progress remain external. A continuing driver keeps the inbox intact
at this cut.

The worker retirement loop now partitions the original set of job
identities between the remaining queue and the returned tokens.
Each physical removal moves one identity between disjoint sets.
At exit the log contains each job exactly once, even when payload
values compare equal and external reads repeatedly drain the count.

The final fleet still contains all original job records. Every
identity in the shutdown log is released, retains only its retirement
rights, and cannot return the credit a second time. Records outside
the batch remain unchanged by this sequence of releases. This
argument ends at the handoff to payload destructors. It does not
assume that untrusted destructors terminate.
