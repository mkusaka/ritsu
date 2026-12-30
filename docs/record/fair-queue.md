# Channel retry reservations

## Feasibility

The bounded channel and rendezvous readers use `FairQueue`. A waiter
selected before it obtains a unit may lose a race. On a loss its
original ticket returns to the queue and enters the overdue set.
This is sufficient to protect the amount reserved for it from later
arrivals. It does not prevent the owner of an outstanding rendezvous
offer from cancelling that offer.

The [reservation proof](../../crates/ritsu/proofs/fair_channel.rs) checks
the count comparisons, insertion at the original ticket, selection
by the existing minimum-key operation and transfer of the displaced
callback. A failing retry wakes nobody. While `n` units are available,
every sleeping reader has at least `n` selected tickets before it, and
every sleeping writer at least one. `covered_retry` proves that a loss
keeps this for any number of waiters, on the production step `rejoin`.
A subsequent single-item consumer with a younger ticket, or no ticket, leaves
enough units for all earlier overdue registrations when it succeeds.

The [production comparisons](../../crates/ritsu/src/channel/fair/reservation.rs)
carry their own contracts. Both the temporal proof and the payload
proof use them. The [source checks](../../scripts/fair-queue.py) guard
the count arguments and the calls at selection and restoration. A
mutation that admits a selected waiter when available supply just
equals the claims ahead of it fails the production contract.
The [FIFO journal](primitives.md#channel-and-lock-histories) checks that
ordered iteration up to the ticket counts precisely the smaller keys.
It assumes the same result from `BTreeSet::range(..ticket).count()`. Mutual exclusion, the collection implementation,
callback delivery and future polls remain assumptions. Closing the queue
uses a separate broadcast. No bounded wall-clock delay is claimed.

[Loom](../../crates/ritsu/loom/tests/retry.rs) races a restored reader
against cancellation of the selected owner of a reserved item. It also
races a lost retry with an older sleeper's cancellation while the oldest
reader holds a selection. The traces check that each observer is retired
exactly once. They use actual ticket methods,
reservation comparisons and cancellation logic under a model mutex.

## Conditional service

The [temporal proof](../../crates/verus-async/temporal/fair_queue.rs) fixes
one ticket at registration in an open bounded queue. A proof starting
there is feasible because the oldest live ticket cannot lose a selection
without polling, and a failed selected poll makes it overdue. These
steps follow from the reservation operations above. The temporal model
assumes that the ticket identities and pending selections in consecutive
mutex cuts refer to those same operations. `start_wait` checks that the
real registration body produces a valid initial prefix with the fresh
ticket present and unselected. Before selection, a repoll can replace
the callback without changing either the ticket or the live domain.
`refresh_wait` checks that internal step with the same shared body.

The rank counts four units per live ticket up to that key, plus a phase
for the oldest live ticket. The phases in descending order are waiting
without a reservation, selected without a reservation, overdue with no
unit and overdue with supply. Before the first loss the unit may be
taken but selection persists. The first lost poll establishes the
reservation. Later arrivals can then take only surplus units. Removing
a ticket decreases rank even if the next oldest starts in the first
phase. The model needs no bound on newer traffic. The `physical_supply`
client projects the full observer map after each supplied item or slot.
Truncating at the target preserves every earlier selection, so younger
keys need not be absent. This includes the case where writers already
have an outstanding turn and no additional callback is selected.
The `physical_cancel` client recomputes the least live key after a
withdrawal. Cancelling a younger key outside the prefix is an internal
step that may still forward an observer into the prefix. Cancelling the
target makes its absence permanent in the temporal model.
`physical_selected` checks the admission comparison, retry restoration
and writer handoff. A successful younger poll projects to consumption
of a surplus unit. A failed younger poll restores itself without
consuming any supply or waking anybody. An exhausted poll
that defers is an internal step. The budget and payload client below
checks those branches separately. `physical_fresh` checks the surplus
rule for a caller without an earlier selection, under the same prefix.

The `first_supply` and `first_loss` clients call minimum extraction and
retry restoration on the concrete observer map. Negative controls
allow a lost selection or a missed reservation, remove protection or
count an unrelated poll as service.

For every waiting reader, the number of older selected readers covers
the available item count. Writers need one such owner while space is
available because the selected writer passes its retry. This implies
that the oldest live key has been selected whenever supply is positive.
The proof checks the minimum extraction and rejected retry against this
invariant. Removing a selected key costs at most one unit of coverage.
The proofs call the shared writer eligibility and retry transfer code,
including the cancellation macro. They check supply, completion and
withdrawal against actual map extraction and the two coverage counts.

This proves eventual service or cancellation if an empty supply eventually
receives a unit and a continuously responsible owner eventually polls.
Younger traffic can continue throughout. `terminal_service` finds the
transition on which the live ticket disappears. If its owner never
cancels, this transition is a selected poll that consumes one unit of
supply. With cancellation enabled either outcome is allowed. This
locates the event even if later transitions overwrite the recorded
event label. A control drops the no-cancellation premise and must fail
the consuming-edge postcondition. The source checker compares the
capacity calculation and the selection sites with the implementation.
For [selected sends and receives](../../crates/ritsu/proofs/fair_payload.rs),
the proof reads the occupancy from the deque itself. It checks the actual
subscription poll, transfer of the value and both queues' retry coverage
within the same transaction. First registration uses the same reservation
comparison and poll. Direct sends and receives check unreserved capacity
against that same deque. A rejected direct send returns the original
value. A successful direct operation leaves every reservation backed
by a value or free slot. Moving a selected callback preserves the
live-key union and keeps waiting and selected owners disjoint.
Tracking owners across separate mutex acquisitions and delivery of
callbacks remain assumptions.
The argument excludes withdrawals of unconsumed rendezvous offers and
closing the channel.

## Receiving several values

`rx.recv_many(&mut out, limit).await` appends a FIFO prefix and returns its
length. Zero limit returns immediately. Otherwise zero means closed and
drained. It waits for one, not for `limit`, which may exceed capacity. The
same endpoints as `recv` support it, including channels without a limit.

Unlike Tokio's single reader, a shared receiver competes for the first
value exactly like `recv`. A selected reader can lose one race. On retry
it becomes overdue if it loses, and subsequent batches must leave one
value per remaining overdue reader while open. These are counts, not
particular messages. After close all readers can run and drain in lock
order. A woken call that is only kept can hold up one value as with `recv`;
dropping it passes on the turn. No append or removal precedes a pending
return, including a cooperative yield. One completed nonzero-limit call
costs one budget unit. Choose a modest limit to bound work under the lock.

Only the first pop can leave a full queue. It starts the [writer chain](#one-waiting-sender-after-another)
after unlock, not a broadcast. The [batch proof](../proof-coverage.md#receiving-several-values)
uses the first receive's retry, withdrawal and writer selection. The
[production loop](../../crates/ritsu/src/channel/many/batch.rs) reserves output
space once, then moves values from the front without another lock. Verus
can check those steps but not `extend` over a deque drain. The generated
checks allow shorter nonempty prefixes while open because their FIFO model
does not track overdue tickets. `overdue_readers_keep_their_share` checks
the reservation count against real tickets.

`cargo +stable test -p ritsu --test recv_many counts -- --nocapture` sends
1,000 messages through 128 places. Each round polls each runnable endpoint
once, senders first. Stop at the last delivery, before shutdown. Counts
include both sides. State lock acquisitions follow from `Subscription::retry`:
one per poll plus another on first registration (no budget in this driver).

| Senders/receivers | Wakes, recv → limit 32 | Polls | State locks |
| --- | --- | --- | --- |
| 1/1 | 0 → 0 | 2,000 → 2,000 | 2,000 → 2,000 |
| 8/1 | 854 → 0 | 2,854 → 1,125 | 3,344 → 1,125 |
| 8/8 | 0 → 581 | 2,000 → 1,993 | 2,000 → 2,287 |

Keep it opt-in for a backlog, especially many senders feeding one consumer.
It does not pay with one of each here. With eight of each a batch leaves
other readers waiting in this schedule. The [earlier trial](../principles.md)
used concurrent workers and a different interface; its timings are not
measurements of this call.

## Blocking batches

A successful batch receive is a supply event for waiting writers.
`physical_writer_batch` checks the same selection as the executable
drain proof. Releasing one or many slots requires the same initial turn.
Later writers pass it on while space remains. This extension concerns
writer service only.

The reader service theorem applies to single-item operations. A competing
`recv_batch_blocking` waits for an unreserved item and then takes the
entire deque, including reserved items. For example, one overdue reader
and two available items permit a swap that leaves no item. A batch
can repeat this even after the reader regains its original position.

The `drain` proof checks the open-queue admission guard, exact sequence
transfer and writer retry coverage. A batch gives all capacity back at
once, so the writer service argument still applies. Reader registrations
survive unchanged.

The `physical_reader_batch` client also checks the production swap and
its effect on the tracked reader prefix. The `finite_batches` theorem
allows any finite number of swaps anywhere in a reader history. Only
a swap that takes the last item away from an overdue head requires a
finite bound. That transition moves the head from ready to waiting,
increasing its phase by exactly one. Charging two units of ghost rank
per such transition makes the combined rank decrease. No runtime counter
is required. A swap before the head has a reservation preserves its
role and cannot invalidate its selection.

Under the same supply and owner fairness, the ticket eventually leaves
and stays absent, including when the reader cancels.
`finite_batch_terminal` identifies the exit as a selected poll consuming
one item when the target never cancels. A batch swap cannot discharge
that obligation. Infinitely many losses of the head reservation are
outside this result.

`physical_offer_withdrawal` checks the same interruption accounting for
rendezvous readers. Removing an unmatched offer takes its writer and
payload from their respective maps. It reduces available supply by one
without changing reader tickets. Dropping an already matched sender
uses no interference allowance. The service result is conditional on
finite losses of the last offer while the head is overdue, the ordinary
supply and owner fairness, and the same reader prefix transitions.
It cannot compel an offering sender
to keep a particular offer alive.

`publish_offer` combines writer registration, payload deposit and
selection of a waiting reader. `accept_selected` links the terminal
reader poll to the oldest remaining writer, returning its observer
and the exact corresponding payload. These are open-channel mutex cuts.
They take the reader identity sets and reservation count from the caller.
The receipt clients below follow each callback after unlocking.

The `reserve_offer`, `consume_offer` and `reclaim_offer` clients also
thread a tracked permission table through the same operations. The receiver's
admission check leaves the entire table intact and returns the unused
observer at zero budget. A successful receiver charges one unit before
extracting the oldest writer's offer and consuming its permission. The sending future can
withdraw only an unmatched value, so a later cancellation of a matched
sender cannot consume the same permission twice. Other live offers retain
their own permissions. The proof pointers represent ownership, without
imposing any per-offer allocation on the Rust implementation.

The `acknowledge_owned` cut also handles closure after detaching all
writer observers. A failed send consumes only its own unmatched value.
A successful send finds no claim left to consume. A quota deferral
preserves both the ticket and every claim in the map. This covers the
sender's decision at the mutex boundary. The projection uses
the shared charge function. A completed acknowledgement always costs
one unit, including a closed error. A blocked refresh or quota deferral
costs none. The initial publication has its own checkpoint. `seal_then_acknowledge`
holds the two observer batches while the sender first defers and then
completes. Both unused poll observers are returned separately. The detached batches
pass to dispatch with separate reader and writer rights. The
`seal_receipts` client keeps separate reader and writer permissions even
when their numeric keys coincide. Returning an unmatched payload leaves
the corresponding detached observer right intact.

## Cancelling a reservation

The open-queue cancellation proof can follow both kinds of receiver
because selection and the decision to notify a blocking reader use the
same mutex. `cancel_live` calls the shared ticket removal, forwarding
and sleeper test. It removes only the cancelled live ticket. A newly
selected observer still belongs to the original live set, and every
other reservation survives. When every item had a reservation, dropping
one overdue receiver leaves at least one available item and requests a
notification if a blocking reader is enrolled.

The `wait_or_release` client checks both lock orders using the actual
enrollment and resume code. An enrolled reader contributes to the
notification test. A later arrival sees unreserved supply and does not
sleep. If supply remains untouched through a resumed reader's recheck,
that reader does not sleep again. The condition variable can select a
different sleeper and competitors can still consume the item.

The count after `BTreeSet::remove` is an input from the collection.
The proof assumes the standard set operation and mutex exclusion.
Delivery through the condition variable and the scheduling of the
reader are separate obligations. The source check follows the lock
release, notification and disposition of the private value.

## Immediate listener retries

Priority queues and actor mailboxes check availability, subscribe and
check again. A competing caller may take a unit before the notified
waiter retries. If every new listener is notified before its first poll,
that loop can continue without a successful operation or a suspension.
`wait_for_retry` spends one unit on that immediate path. A listener
that already returned pending does not spend the resuming turn's last
unit merely to recheck availability.

The `retry_prefix` proof calls the [same first-poll
decision](../../crates/ritsu/src/channel/retry_charge.rs) and the quota
charge function as the runtime. It bounds the
number of immediate retries by the initial quota, even if an observer
consumes additional quota. It assumes an active, finite Ritsu poll quota,
a thread-local balance that never increases within the turn, and control
return from user code. The `suspended_prefix` proof permits an arbitrary nonempty
sequence of pending polls with independently refreshed budgets.
A negative control keeps the first-poll flag set after suspension.
[Loom](../../crates/ritsu/loom/tests/wait_map.rs) races detachment against
the first two refreshes, then completes any remaining listener. The
retry spends a unit exactly when detachment selected an empty slot.
Otherwise the callback belongs to the most recent pending poll.
The runtime tests detach real listeners before polling and during
suspension. Broadcast and watch also guard against a
publisher delayed after unlocking. Its change may have been seen before
the observer registration, so a late notification can be stale even
when no other reader can consume this cursor's revision.

## Cooperative quota

Charge successful and terminal grants, including a ticket selected
during a previous poll. Pending registrations do not consume quota.
A wait that already owns a retry can remain selected across a quota
yield, so cancelling it still uses the ordinary forwarding rule.

The [budget cut](../../crates/ritsu/proofs/fair_payload.rs) proves that the
exhausted-path preview agrees with the grant decision. It calls the
actual registration, restoration and charge steps. A deferred grant
keeps both the queue and ticket unchanged. A blocked poll installs the
current observer, even when no quota remains. This avoids an immediate
self-wake loop over a prefix of blocked children. The runtime performs
the charge under the lock before delivering callbacks, so an operation
cannot refund work performed by a reentrant observer. The proof takes
the thread-local quota at the lock boundary as input and assumes a
fresh quota on a later executor poll.

The executable `tracked_poll` proof derives the selected set from live
tickets minus registered keys. A new registration cannot reclaim an older
selection. A blocked retry records the owner's reservation and selects
nobody. A quota deferral preserves all three sets. Every non-grant
maintains coverage for the same supply.

For a selected reader or writer with positive quota, the same poll feeds
the actual deque transfer and both callback selections. Its result spends
exactly one unit and erases only the granted ticket's reservation. These
are obligations for the temporal projection. The proofs do not establish
that every caller preserves supply coverage across locks or that a
callback leads to another poll.

## Deferred message construction

A sender can provide an internal converter so that a rejected call
returns the initial input. The conversion boundary is observable at the
same lock cut as admission. `try_build` checks direct sends and
`poll_build` checks queued senders, including the race where room appears
between the fast path and the second lock acquisition. The latter
passes a turn while room remains even if it never needed a ticket.
The proof includes losing retries, budget deferrals and terminal replies
under the coverage invariant.
The proofs require a callable converter only on an open grant. A blocked
poll leaves both input and converter in place. Rejection returns the
input, and success appends the converter's result to the same deque
whose length determined admission.

The [source checks](../../scripts/fair-queue.py) cover both conversion sites
and delivery after unlocking. They assume the internal builder neither
reenters the queue nor unwinds and that it satisfies its own contract.
No claim is made about arbitrary user code running under the lock.

## Rendezvous ownership

A sender spends one unit to publish an offer. A later acknowledgement
or rejection spends a separate unit. A poll that refreshes the observer
of an unmatched offer is free. The receiving side charges a grant before
accepting the offer. Cancelling a selected receiver during deferral
leaves the offer with its sender and passes the retry to the next waiter.

The [offer proof](../../crates/ritsu/proofs/rendezvous.rs) tracks one linear
allocation through acceptance or closure, a deferred acknowledgement
and a later poll. If acceptance won, closing before acknowledgement
cannot give the payload back to the sender. Otherwise, closure returns
the original payload with the send error. Source checks cover the
budget tests and charge sites. These are ownership claims. Progress
also requires the matching peer to keep its offer active.

## Priority queue service

A proof for an **accepted** message is feasible without an upper bound on
how often a higher-priority sender may arrive. The sequence number resets
only on an empty queue. As long as this message remains in the map,
every successful insert consumes one of a finite number of remaining
sequence numbers, including the last one that seals the queue.
Only a strictly higher priority can increase the number of messages
through the target in queue order. Each receive while the message is
present shortens that prefix by exactly one. The proof adds remaining
serial numbers to the rank only for priorities below the maximum.
A message at priority 255 therefore requires exactly its initial prefix
length in successful receives, unless the last receiver leaves first.
Final receiver departure detaches the entire queue.

The service assumption must concern successful receives or final
disconnection, including the quota and scheduling needed to reach the
lock. An active producer alone is insufficient. The resulting bound can
exceed practical run lengths. This does not promise a useful latency
limit for a low priority message, admission to a sender waiting for a
slot, or fairness between competing receivers.

The [priority proof](../../crates/verus-async/temporal/priority_service.rs)
tracks the original composite priority key. `purge_and_drop` follows
last-receiver detachment to the exact index visited by the ordered
disposal loop. Equal-valued payloads remain distinct. The proof uses
the disposition returned by the panic adapter and requires the adapter
to return, including after a secondary fault.

## Detached callback service

The bounded and rendezvous close paths use the same
[ordered callback proof](../../crates/verus-async/temporal/batch_observers.rs).
It consumes the exact permission of the next reader, then the next writer
when no readers remain. Selection and callback return each discharge one
unit of work. A callback fault is either the first saved fault or a
secondary payload returned for isolation. The detached maps belong to
the dispatcher throughout. Reentrant activity may use the live registry.

The ordered map iterator, unwind capture, callback termination and
eventual scheduling of each outstanding callback remain assumptions.
On explicit close, the saved failure is identified by its original
side and key. Every other fault follows that key in dispatch order and
has a receipt from the disposal adapter. Guarded close saves no fault
and requires a disposal receipt for every fault. A second negative
control skips disposal and must fail at the missing receipt.
The `dispatch_all` loop returns an empty rights table for both sides,
plus a ghost receipt for each original registration. A negative control
stops at the end of the reader map, leaving writer callbacks unpaid.
The two sides can have the same numeric ticket and same underlying
waker. A regression test covers this case with two failing callbacks
and checks that the sender still receives its unmatched payload.

`close_and_dispatch` connects the bounded close operation to this
loop. It keeps the discarded FIFO values alive while all callbacks
run. `retire_last_consumer` follows every discarded
value through the shared batch loop in FIFO order, including after a
prior explicit close. It checks the first eligible payload failure and
each required disposal after the guarded wake pass.
`dispatch_after_ack` covers a rendezvous close in which a sender
exhausts its budget, retries and recovers its unmatched offer before
the detached maps run. The receipt for that exact writer remains
necessary even when a reader has already failed.

`deliver_offer` follows a selected rendezvous receive. The granted
reader leaves the waiting map unchanged and never forwards a second
reader. The accepted payload and the writer observer consume permissions
at the same minimum ticket. After retiring the reader's local clone,
the adapter invokes that writer and isolates any reported panic before
returning the value. Deferral retires the clone but retains both maps.
A regression uses two equal payloads with distinct allocation identities.

`cancel_and_dispose` removes the writer and value permissions at the
same ticket and feeds the observer followed by the input to the shared
visit loop. A previously matched offer has no observer or value left,
so cancellation can only discard an empty input. The adapter's capture
of panics and conversion of action objects into destructor calls remain
trusted. A regression makes both destructors panic in one cancellation.

`dispatch_supply` allocates the writer and value permissions at the
same fresh ticket. It takes the oldest reader permission, if present,
and isolates a failed callback without withdrawing the offer.
`first_exchange` starts at three empty maps and follows one pending
reader through supply, wake, successful receive, writer wake and
acknowledgement. Both callbacks can report failure. This composition
assumes a budgeted retry for each peer and no intervening mutation of
the live maps. It does not establish when either peer is polled.
A negative control exchanges the sender's observer with the receiver's
repoll clone. Queue lengths and payloads agree, but the observer
identity check must fail at offer publication.

`recover_after_loss` starts when a selected head finds no value. The
same ticket is restored in front of an arbitrary younger reader map.
On replacement supply a fresh receiver sees no surplus, and a deferred
head retains the exact offer and sender rights. The next admitted poll
takes that offer without changing any younger reader or its permission.
The returned history witnesses the duty change from supply to owner,
strict rank decrease on supply, no rank change on deferral and zero
remaining debt after acceptance. The proof assumes no intervening
withdrawal of the replacement and no
reentrant mutation of the queue during callbacks.

`refresh_registered` replaces an unmatched writer's observer and its
permission even at zero budget. It leaves all offered values in place.
`reentrant_take` checks a successful direct receive of that oldest
offer during retirement of the old observer. Only the replacement can
receive the committed wake. The proof models the two lock acquisitions
and assumes the guarded callback adapter returns. A regression accepts
the value from the old waker's destructor and then panics.

## One waiting sender after another

A receive wakes a sender only if the queue was full. Each sender that was served wakes the
next one while there is room. So a send that was woken and is only kept stops all others that
wait, also with many places free. Tokio gives each free place to one waiting sender.

One wake for each place that is freed was tried on 2026-12-28. The proof would allow it: `demand` would then
be the number of free places for senders as well, as it is the number of values for receivers. The
order of the senders stays the same. If ten places are drained while ten senders wait, both ways need ten
wakes and ten polls, and the ten senders run in one round and not in ten.

But under a steady load with more senders than receivers it costs more. Today a new send
often finds a free place and never waits. With a wake for each place, nearly each message
wakes a sender, and a new send can still take the place before it runs. Polls and wakes for 1,000
messages in a deterministic load, before and with a wake for each place:

| Senders, receivers | Places | Polls | Wakes |
| --- | --- | --- | --- |
| 10, 1 | 10 | 2,581 to 2,997 | 581 to 997 |
| 10, 1 | 64 | 2,479 to 2,997 | 478 to 997 |
| 32, 4 | 10 | 2,548 to 3,001 | 548 to 1,001 |
| 32, 4, half of the steps with a call that does not wait | 64 | 1,634 to 2,295 | 310 to 995 |
| 32, 32 | 4 | 3,387 to 3,863 | 1,386 to 1,863 |
| 32, 32 | 10 | 2,224 to 2,223 | 223 to 223 |

So the chain stays, and `send` documents what a kept future does. These are counts, not times.

## Broadcast disposal

The cursor destructor is amenable to direct verification at two cuts.
For a departing slower reader, `release_prefix` already proves which
slots leave the actual deque. Its vector can feed the same visit proof
as FIFO cancellation. For a final reader the detached deque contains
the entire old history. Its consuming iterator can be projected by
repeated front removal. This assumes standard iterator order and
mutex exclusion. The owned value at each slot is the channel's Arc,
so a visit retires that reference. It need not run the inner destructor
if an application retains another reference. Callback termination
and unwind isolation remain external.

The [disposal proof](../../crates/ritsu/proofs/fanout_disposal.rs) checks
both paths. `retire_slowest` records one outcome per released slot
and keeps the precise suffix and boundary count. `retire_final`
starts with the full history and resets the boundary count. Both use
the same checked visit body. A regression covers two panicking entries
in each mode and a held reference that outlives the slower cursor.

`depart_front` also checks the complete cursor inventory. Starting
with the withdrawing reader in the first bucket, it proves the counts
at every surviving boundary after any number of consecutive releases.
When a nonempty prefix is retired, every surviving cursor already lies
at or beyond the new oldest revision. Removing the slower receiver
alone cannot create a lag report for a peer.

`publish_history` establishes the same inventory after appending
an entry. On eviction the two earliest boundary counts merge, all
later counts follow their retained entries and the new final boundary
is empty. Capacity, revision exhaustion and rejection without readers
are checked at this publication cut.

`transfer_oldest` takes the channel's reference when the final
reader at the front consumes that entry. The proof models mutation of
the next count as pop, update and push under the same lock. It checks
the returned value, unchanged suffix and every surviving reader count.
Source checks pin the boundary index and the choice of move or clone.

When peers share the oldest boundary, the same proof shows that the
channel keeps its reference and the head count decreases by exactly
one. The caller's clone still relies on Arc. `report_lag` proves that
reporting the skipped revisions leaves the reader on the same boundary.
When disposal empties the deque, all surviving subscribers occupy the
first boundary, so the next publication still has an interested reader.

`membership_slot` checks subscription at the end and cloning at
the current cursor, including a lagged cursor at the front. Departure
subtracts exactly one from the same count. The proof projects the
indexed mutable borrow to one slot and a sequence update. Its result
preserves all payloads and bounds the increment by the live population.

`transfer_later` checks the two neighboring counts used by an
interior read. It preserves every stored value, leaves the positive
front count intact and returns the exact position to clone.

## Watch replacement

The watch history always contains one slot. Its optimistic update is
amenable to a lock-boundary proof using the same checked revision and
append bodies as broadcast. In particular a stale snapshot must preserve
the current value. A retry can be charged to a strictly newer revision
as long as competing writers obey the revision protocol. The check
cannot prove user code returns or that the calling thread reacquires
the mutex. Callback execution, Arc cloning and contention at the lock
remain assumptions. This is a synchronous retry with no useful latency
bound under sustained conflict.

The [watch proof](../../crates/ritsu/proofs/watch_replace.rs) calls the
[production decision](../../crates/ritsu/src/channel/fanout/update.rs)
with its attached contract under the history lock. It carries
one permission for the channel's current reference. An unconditional
replacement returns the displaced reference. A guarded replacement
returns the candidate on close or hands it to the discard adapter on
conflict, leaving the same reference installed at that cut. Only the
commit path notifies. A regression uses the stale candidate's destructor
to publish a third value and checks that the next attempt sees it.

`stale_attempt` checks a competing replacement between the snapshot
and commit. At the maximum revision the competing publication seals
the channel, so the pending candidate returns to its caller instead
of becoming eligible for another retry. At every lower revision the
conflict disposes the candidate and decreases the remaining serial
range. It never replaces the newer value.

`conflict_prefix` replays any finite sequence with one competing
publication per attempt. Each conflict spends one serial. Its result
retains the precise displaced-value order, the current reference and
all unprocessed inputs if serial exhaustion stopped the replay.

[Loom](../../crates/ritsu/loom/tests/fanout.rs) also runs two editors from
the same snapshot with the actual publication decision. It checks the
old value, the winner and the rejected input in both serial orders, at
zero and at the last available revision. Integer identities stand in
for immutable references. The model omits user code and delivery.

## Post-commit notifications

A selected sender can both enqueue an item for a reader and release
another sender when there is still room. The `deliver_push` proof
connects these two selections to the
[production dispatcher](../../crates/ritsu/src/channel/wake_pair.rs).
Each result belongs to the observer removed from the corresponding
ticket map. The writer's callback can report a failure and the reader
still gets its own result. The runtime uses unit results and catches
failures inside the adapter. The proof assumes this adapter returns.
It describes the queue at commit, without constraining later operations
from reentrant callbacks. The source check pins writer-before-reader
order after unlocking. A capacity-two test panics in the writer callback
and checks both deliveries and both subsequent payloads.

A reader can cancel between selection and delivery. If the committed
item is still present and no other queue operation intervenes,
`cancel_before_delivery` checks the two successive minima on the
actual map. Cancellation hands off a strictly later ticket or leaves
an empty waiting map. The detached callback still belongs to the
original ticket. The [Loom race](../../crates/ritsu/loom/tests/retry.rs)
also lets the successor consume the payload before that callback runs.
A runtime regression drops the selected receive from the writer callback.
The successor wakes inside cancellation before the original reader's
callback runs, then consumes the committed item exactly once.

The `claim_if` contracts identify when a selection is required. A
successful publication selects the minimum waiting reader. A queued
publication passes the writer turn only while room remains. A receive
or blocking drain starts the writer chain only on a full-to-writable
transition. On disabled paths the observed map is unchanged and no
callback is returned. These cuts concern an open queue. Close uses a
separate broadcast.

## Fair turns and payload ownership

The [owned transactions](../../crates/ritsu/proofs/shared/fair_slots.rs)
instantiate the selected sender, selected receiver and blocking drain
with the [same slot permissions](../../crates/ritsu/proofs/shared/fifo_slots.rs)
as the channel journal. Successful admission appends the initialized
permission. The receiving cut takes the head permission and returns its
value. Each cut keeps the original retry, budget and callback obligations.
An unsuccessful drain retains every permission. A successful swap hands
the entire sequence to the checked release loop in FIFO order.

These permissions witness exclusive ownership of inline payloads. They
add no allocation to a Rust channel. The claims apply at individual
mutex cuts and rely on the correspondence between the supplied reserved
counts and the live tickets.

The direct open-channel operations use the same invariant. A full or
fully reserved send returns exactly its input. A receive with no free
unit preserves the entire permission sequence even if items are present.
A successful receive returns the value witnessed by the head permission
and leaves at least the reserved number of live slots.

For a queued send, `queued_offer` tracks the same private permission
through every outcome. Deferral retains it. A selected sender losing
the race retains both the permission and its original ticket and gains
the overdue claim. Close returns the original value. Only a successful
send transfers the permission to the tail and selects both eligible
callbacks. A blocked sender wakes nobody.

The receiver cut also covers close after the two observer maps have
detached. `queued_receive` drains the exact head permission even when a
previously overdue reader reserved it. Closing cannot produce a second
writer callback. Empty closure returns end of stream and a deferred
attempt changes neither the FIFO nor the permission sequence.

A pending turn now exposes the live ticket set, reservations and
selected coverage required for withdrawal. For a registered writer in
an open channel, `cancel_pending` passes these facts to the real
cancellation cut and consumes the private permission. It either retires
the registration or forwards the retry, then performs the final input
visit through the same failure-aware loop as the journal. The map can
change between poll and cancellation if the intervening cut preserves
the pending invariant and private right. A never-registered input
relies on Rust field destruction.

`withdraw_live` preserves this invariant for the remaining population.
Withdrawal of a sleeping future removes only its registration. A detached
future transfers to the oldest observer only when supply exists. If
supply is absent, the observer map cannot change. The reader branch
also accounts for the blocking notification when removing a reservation
exposes a value.

The complementary `close_then_cancel` cut uses the production close
and cancellation operations. Close detaches both registration maps.
A sender cancelled before dispatch still owns its private value, but
can neither retire the detached waker nor select a replacement. Its
only visit is the input destructor. The proof returns the two complete
maps for the separate close dispatcher and preserves the queued prefix.

The [transmit proof](../../crates/ritsu/proofs/shared/fair_observers.rs)
keeps separate reader and writer permissions using the temporal
[observer book](../../crates/verus-async/temporal/registered_observers.rs).
It combines the selected send, payload transfer, wake ownership and
production dispatcher in one cut. The supplied waker returns unused.
Each selected registration consumes exactly its own permission and the
corresponding receipt describes that observer, even when the two ticket
numbers coincide. Mutex serialization and callback return remain
assumptions. The cut does not exclude reentry after unlock.

`cancel_registered` follows the pending sender's ticket through cancellation
with both the private input permission and the writer observer book. A still
registered sender retires its exact observer. An already selected sender may
forward the next eligible callback and cannot recover its own detached right.
The trace consumes the unsent value last even if the earlier callback failed.
The callback outcome model assumes that the runtime catches each unwind.

`poll_registered` connects budgeted reader and writer polling to that same
book. A deferred or granted poll returns the supplied observer intact. A
pending poll installs it and returns a displaced registration if present.
Every other right remains unchanged.

A selected sender that loses its turn and is dropped at once retires its own
observer and wakes nobody. The four-sender regression in `native_sync`
exercises this schedule at zero remaining budget.

The temporal client `cancel_with_owner` uses the same registration book
for both bounded queue roles. Its `step` identifies the cancelled ticket
in the service prefix while its executable result distinguishes retirement,
forwarding the oldest remaining registration, and no callback. It retains
the blocking-reader notification condition when a reservation disappears.
Callback delivery after the transaction still relies on dispatcher progress.

`service_with_owner` uses the same observer handoff proof as the metered
poll and checks the queue's temporal rank on the resulting service step.
The head's required poll strictly decreases that rank. Other selected
polls cannot increase it. A grant requires and spends one unit, while a
lost turn can restore its observer at zero budget. Repeated deferral while
grantable still needs the quota fairness assumption.

`pending_session` follows a fresh ticket from registration through
replacement to immediate cancellation. Both observer values return in
order, the original map and permission book are restored, and the counter
advances once. The replacement stutters and the withdrawal is a terminal
cancellation. For both physical clients, the exit predicate distinguishes
target cancellation from a grant even when other tickets also disappear
from the prefix in the surrounding execution.

`withdraw_after_loss` composes the exhausted retry with an immediate
drop for either bounded role. The first step keeps coverage of the
whole queue, including tickets after the tracked prefix, and wakes nobody.
The drop returns the exact restored observer, removes its reservation
without a second transfer, and preserves the blocking notification rule.
This cut assumes no intervening queue operation.

`withdraw_in_callback` covers a different interleaving. The owner of
a selected retry cancels while a unit remains available. Its first
forwarded observer drops the newly selected operation from inside
`wake`. This second withdrawal cannot retire that observer a second
time. It notifies the next waiter if the remaining map is nonempty.
Both steps carry the full reservation and permission maps. An executable
test drives the nested drop on both sides of a capacity-one channel.

For senders, `nested_sender_drop` also consumes both pending payload
permissions. It extracts the first wake, executes the nested withdrawal
and passes its actual result to the outer catch adapter. The next
observer, when present, comes from the remaining writer book. The
adapter models a normally entered callback that returns or propagates
the nested panic unchanged. Both private payloads are visited even when
both destructors fail, and the outer failure cannot replace the earlier
one. A regression checks the surviving waiter and panic identity. The
control in `channel-control.sh` suppresses the final result after both
visits. Arbitrary user callback bodies, Rust unwinding and lock exclusion
remain external assumptions.

The [withdrawal plan](../../crates/ritsu/src/channel/withdrawal.rs) used by
the bounded and rendezvous paths is checked directly. It fixes the two
observer roles and places discard last without moving the pending value
into the plan. The permission proofs use that plan to produce the visit
sequence. The source check still covers iterator order and invocation
of the actual waker or destructor. A separate control changes the
successor from wake to retire in the production plan.

A ticketless send can still own an input before the first poll or
after cooperative budget deferral. `ticketless_drop` establishes that
neither case changes the observer map or accepted FIFO and that the
only visit owns the pending payload. On the runtime side, a consumed
input skips the guard. An outstanding input with drop glue goes through
the same guarded discard used after registration. The subprocess tests
cover ordinary cancellation and cancellation during a separate unwind.

## Final endpoint ownership

`release_last_reader` and `release_last_writer` take the endpoint group
through its last checked decrement, the production role decision and
the guarded dispatch loop. A final producer leaves accepted values
available. A final consumer drains them even if another close ran
earlier. The outstanding poll ledgers survive both calls. `release_both`
composes the two orders without intervening channel operations and
with any destructor failure caught before continuing. Only the first
close can own the old observers. The two groups retire and the FIFO is
empty after both calls.

The source check ties each endpoint wrapper to its role and checks
the close body through the final payload visit. The regression leaves
an observer registered with an intentionally forgotten inline send
carrying no private value. Both destructor orders exercise SPSC, MPSC
and MPMC with a failing wake and a failing accepted payload. This
relies on Rust invoking the group destructor exactly once for the
last strong reference. The checked counter abstracts the standard
library implementation.

`repoll_after_producers` and `repoll_after_consumers` continue past
the detached batch. On a supplied terminal poll, the reader takes the
retained head or observes end of stream. The writer gets its exact
private input back, even after the consumer reported a FIFO destructor
failure. Neither operation reinstalls its waker. The claims assume
quota, no intervening queue operation, and that the task is polled
independently if its wake failed. Tests drive these turns manually.

`exchange_members` allows any finite sequence of clone and release
pairs with either handle surviving. Each exchange preserves the group's
counter identity and destructor authority. `repoll_after_handoffs` passes
the surviving sender into final release and then polls a pending reader.
The regression changes owners after a committed wake has failed and
checks that no non-final release wakes the second reader. This argument
covers one-to-two-to-one exchanges. It assumes the standard library's
strong-count operations are linearizable.

## Replacing a forgotten exclusive registration

Safe code can forget a pending operation, end its mutable borrow and
start a new one. On the exclusive side of SPSC or MPSC, the new borrow
proves that any earlier registration on that side has no pollable owner.
If that registration remains queued, the new future adopts its key at
the locked recheck and updates its waker. The old observer retires after
unlock. If selection or closure won the race, the queue is empty and
normal readiness and budget rules apply. Without a replacement the old
observer may still receive one wake. Shared endpoints never adopt keys.

`recover_exclusive` checks the singleton queued case, including a spent
budget or exhausted ticket counter. The refreshed observer owns the
next selection. The source check ties the recovery branch to the two
exclusive wrappers. Loom races it with selection and close, while
runtime tests forget real inline operations. The argument assumes
Rust's exclusive borrowing and covers observer transfer only. It cannot
recover values intentionally leaked by forgetting a future or promise
service for outstanding forgotten calls on shared endpoints.

### Batch ownership through a writer callback

The [batch dispatch cut](../../crates/ritsu/proofs/shared/fair_observers.rs)
keeps the detached payload permissions until the selected writer's
callback returns. It removes only that writer's observer permission,
relates the receipt to the exact observer and then recovers all input
values in order. The rejected case keeps both books and runs no callback.
The writer book describes the locked selection, before possible reentry.
The runtime test closes the queue and panics from the callback. It checks
that both detached values retain their identity and that the rejected
sender recovers its original input. Catching the unwind and callback
termination remain assumptions.

The selected-reader cut in the same proof retains the head value across
retirement of its unused poll observer and delivery of the selected writer.
It consumes one unit of budget, leaves the reader book intact and returns
independent callback receipts. The [committed transfer test](../../crates/ritsu/tests/committed.rs)
refills the slot from the writer callback before panicking. It checks
the original reader result, the nested input, and the overdue sender's
eventual priority against a fresh send.

### Returning an overdue reader reservation

When all remaining values are reserved, dropping one selected overdue
reader frees exactly one item. The [combined cut](../../crates/ritsu/proofs/shared/fair_observers.rs)
checks that a registered sleeper receives a signal, then follows the
serialization in which it takes the data lock before the forwarded reader.
One head permission leaves the FIFO. The remaining length equals the
remaining reservation count. The forwarded reader and the writer selected
on a full-to-writable transition retain distinct callback permissions.

The existing blocking test exercises actual notification. A [reentrant
test](../../crates/ritsu/tests/committed.rs) forces the same queue transition
from inside the forwarded callback. Both callbacks panic and the next
poll recovers the reader's original ticket. The proof does not choose
which thread runs next or assume that a notification transfers a value.

The same cut now checks the condition-variable counter for both orders
of enrollment and reservation release. A receiver that joins first
increments the count, receives a notification opportunity and decrements
it after reacquiring the mutex. One arriving later observes the released
unit without enrolling. Given that it next holds the mutex, either path
takes the same head value and leaves the other sleepers counted. A
[Loom race](../../crates/ritsu/loom/tests/retry.rs) also lets the forwarded
reader win, in which case a writer can supply the next value. The proof
assumes notification delivery and does not choose among sleeping threads.
