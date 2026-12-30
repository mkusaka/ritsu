# Channel retry reservations

FIFO orders the values in a [buffered channel](../crates/ritsu/src/channel.rs).
It does not order completion of concurrent calls. A reader needs one value;
a bounded writer needs one free slot. Each side has its own
[wait queue](../crates/ritsu/src/channel/fair.rs).

## Who can take a unit?

1. A new caller can take a unit only if more are available than there are
   overdue tickets. Otherwise an async caller registers a waker.
2. Selection removes the oldest waiting registration. It grants a retry,
   not the value or slot. A poll before selection only refreshes the waker.
3. A selected caller can take a unit if enough remain for all older overdue
   tickets. If it loses, it registers again with the same ticket, now overdue.
   New callers can no longer take its share.

Dropping the operation removes its reservation. A new exclusive borrow can
recover a forgotten registration still in the queue, not a waker already
selected. A shared handle does not establish that the previous call is dead.
Closing wakes both sides. Writers fail; readers can drain the remaining
values without respecting reservations.

The [FIFO history](record/primitives.md#channel-and-lock-histories) tracks
accepted values and overdue ticket identities together. With one free slot
and one overdue writer, a new try-send returns `Full` without changing the
history. Close counts registrations, not distinct tasks. Close requests each observer still
in the two maps once. A retry already selected is not there, even if its
callback has not run. Last receiver drop can discard the undrained suffix.

## One waiting sender after another

Popping from a full queue starts a writer wake chain. A writer that waited
and then enqueues while space remains passes the turn on. Each enqueue can
also select a reader. See the [writer conditions](../crates/ritsu/src/writer_steps.rs)
and [handoff evidence](record/fair-queue.md#one-waiting-sender-after-another).

This is not a time bound. The other side must supply units, callbacks must
run, and selected operations must be polled again or dropped. Holding an
overdue operation can keep a unit unavailable. The [queue proof](../crates/ritsu/proofs/fair_channel.rs)
supplies the selection and retry lemmas used by the journal. The
[payload proof](../crates/ritsu/proofs/fair_payload.rs) also checks individual
transfers and callbacks. Neither schedules the executor.

## Receiving several values

[`recv_many`](../crates/ritsu/src/channel/many.rs) with a zero limit returns
zero immediately. Otherwise it waits for one value, not a full batch. Zero
then means closed and drained. The first value uses the ordinary turn. While
open, extra values exclude all outstanding overdue shares. Cancellation
before the transfer changes neither the FIFO nor the output vector.
[Batch evidence](record/fair-queue.md#receiving-several-values).

## Cooperative quota

A [budgeted poll](../crates/ritsu/src/coop.rs) starts with 64 units. A
checkpoint that finds none left wakes the task and yields. This limits work
at checkpoints, not time in user code. A budget yield is not evidence that
the queue was empty or full. [Quota evidence](record/fair-queue.md#cooperative-quota).

[Full record](record/fair-queue.md), including blocking batches, cancellation,
callback failure, rendezvous, priority and fan-out. The buffered FIFO rules
above are not a service guarantee for those other channel types.
