# Channel retry reservations

## Feasibility

The bounded channel and rendezvous readers use `FairQueue`. A waiter
selected before it obtains a unit may lose a race. On a loss its
original ticket returns to the queue and enters the overdue set.
This is sufficient to protect the amount reserved for it from later
arrivals. It does not prevent the owner of an outstanding rendezvous
offer from cancelling that offer.

The [reservation proof](../crates/ritsu/proofs/fair_channel.rs) checks
the count comparisons, insertion at the original ticket, selection
by the existing minimum-key operation and transfer of the displaced
callback. A failing retry with a unit available must pass the retry
to an older waiting observer or leave another older observer selected.
A subsequent single-item consumer with a younger ticket, or no ticket, leaves
enough units for all earlier overdue registrations when it succeeds.

The [source checks](../scripts/fair-queue.py) compare the registration,
selection, restoration and reservation operations used in the runtime.
The proof models `BTreeSet::range(..ticket).count()` as the size of
the set of smaller keys. Mutual exclusion, the collection implementation,
callback delivery and future polls remain assumptions. Closing the queue
uses a separate broadcast. No bounded wall-clock delay is claimed.

## Conditional service

The [temporal proof](../crates/verus-async/temporal/fair_queue.rs) fixes
one overdue ticket in an open bounded queue. It counts twice the number
of live tickets up to that key, plus one when no unit is available.
A successful poll removes one ticket even if it consumes the last unit.
Later arrivals can use surplus units while preserving a positive balance.
A failed retry leaves the prefix intact. Cancellation removes one key.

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
Younger traffic can continue throughout. The source checker compares the
capacity calculation and the selection sites with the implementation.
For [selected sends and receives](../crates/ritsu/proofs/fair_payload.rs),
the proof reads the occupancy from the deque itself. It checks the actual
subscription poll, transfer of the value and both queues' retry coverage
within the same transaction. First registration uses the same reservation
comparison and poll. Tracking owners across separate mutex acquisitions
and linking all direct callers to these transactions remain assumptions.
The argument excludes withdrawals of unconsumed rendezvous offers and
closing the channel.

## Blocking batches

The reader service theorem applies to single-item operations. A competing
`recv_batch_blocking` waits for an unreserved item and then takes the
entire deque, including reserved items. For example, one overdue reader
and two available items permit a swap that leaves no item. A batch
can repeat this even after the reader regains its original position.

The `drain` proof checks the open-queue admission guard, exact sequence
transfer and writer retry coverage. A batch gives all capacity back at
once, so the writer service argument still applies. Reader registrations
survive unchanged. The reader service argument resumes on a suffix
without further batch swaps.
