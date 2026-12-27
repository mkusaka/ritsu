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
A subsequent consumer with a younger ticket, or no ticket, leaves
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

This proves eventual service or cancellation if an empty supply eventually
receives a unit, the oldest live ticket is selected whenever a unit exists,
and that selected owner eventually polls if it remains responsible.
Younger traffic can continue throughout. The oldest-selection condition
is a queue invariant required at the lock boundary. The argument excludes
withdrawals of unconsumed rendezvous offers and closing the channel.
