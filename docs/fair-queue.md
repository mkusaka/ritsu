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
