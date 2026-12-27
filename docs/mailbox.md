# Experimental bounded async mailbox

`ritsu::internal::mailbox::channel::<T>()` provides seven slots, cloneable senders
and one receiver on targets with 64-bit atomics. It is opt-in by API.
Existing channels and scheduler queues are unchanged.

The shared allocation embeds the ticket word. A mutex protects the
payload array and serializes ticket admission,
removal and closure. Each occupied slot corresponds to one entry in the
[ticket FIFO](queue.md) while the channel is live. Reuse starts only
after the receiver has taken the old value. The ticket primitive alone
is lock-free. Even a try operation can briefly wait for the mutex.
No mutex guard survives an await. Notifications and payload drops happen
after releasing the mutex. Each direction allocates its listener queue
on the first failed check. A panicking wake is isolated so that committed
transfers can return and receiver teardown can still release every slot.

- `try_send` returns Full or Closed with the original value. `send`
  waits for space and returns the value on closure. A pending send owns
  its uncommitted value. Cancelling it drops that value.
- `try_recv` distinguishes Empty from Closed. `recv` fails after
  closure and drain. Cancelling a pending receive consumes nothing.
- `Receiver::close` and last sender drop seal admission and wake waiters.
  Receiver drop also discards all buffered values immediately.

Both asynchronous operations retry after registering an event listener
before sleeping. Freeing a slot wakes all waiting writers so cancellation
of a notified writer cannot strand capacity. Under contention that policy
can cause redundant polls. Waiting writers have no fairness guarantee.

Run `cargo nextest run -p ritsu --locked --test mailbox` for cancellation,
closure, callback panic, drop and concurrent producer coverage. Loom
executes the production CAS and payload helpers while racing slot reuse
against closure and retirement.

## Ownership proof

[The mailbox proof](../crates/ritsu/proofs/mailbox.rs) includes the
verus-memory packed ticket proof. It uses an exclusive atomic permission
for the mutex critical section. The observed ticket word must equal the
commit pre-state, so a failed strong CAS is impossible. For each live
state, the FIFO has distinct indices into occupied slots and its length
equals the number of occupied slots. Looking up those indices defines
the payload sequence.

Verus checks the [slot operations](../crates/ritsu/src/mailbox_steps.rs)
directly. Vacancy returns the lowest free index. A negative control makes
it skip a free cell when the next one is also empty. The composition
proves that insertion appends, removal returns the
oldest value, closure preserves the pending sequence and receiver teardown
moves the entire array out. After retirement the ticket word can still
name slots whose values now belong to the detached array. For nonempty
mailboxes that state cannot satisfy live alignment. A producer needs
only the sealed flag to reject its original input. The
`retire_then_reject` client follows close, detachment, a late send and
last-producer close using the same atomic permission, including when
the earlier closure was explicit. The asynchronous send proof also
admits a sealed state without aligned payloads. The proof trusts the mutex coupling, actual
atomic orderings, Rust endpoint lifetimes, callback delivery and Drop glue.
The listener retry proof and its scheduling assumptions are described below.

## Same-thread measurement

Run `cargo +stable run --release --locked --manifest-path perf/Cargo.toml --bin mailbox`.
Each iteration sends one or seven usize values and drains them in order.
Cold iterations construct and drop a new pair. Warm iterations reuse it.
Both channels have capacity seven. The times below are median milliseconds
for 8,192 iterations across twelve rounds after warmup on CPU 2.

| Pair | Width | Prior | Inline and deferred | Tokio MPSC |
| --- | ---: | ---: | ---: | ---: |
| Cold | 1 | 1.169 | 0.593 | 0.762 |
| Cold | 7 | 2.335 | 1.361 | 1.862 |
| Warm | 1 | 0.190 | 0.130 | 0.167 |
| Warm | 7 | 1.379 | 0.913 | 1.396 |

Cold Ritsu requested 208 bytes in two allocations, down from 472 in
five. Tokio requested 800 bytes in two. These runs do not measure
suspension, contention or the first allocation on the waiting path.

## Wait progress

The listener proof includes
[mailbox progress](../crates/verus-async/temporal/mailbox_progress.rs).
The [retry decisions](../crates/ritsu/src/mailbox_retry.rs) use the same
error enums in the temporal proof and runtime. They distinguish a full
queue from closure and
keep the original offer until a successful commit or rejection. The proof
connects the packed-word and slot transitions to those branches at both
checks. Metered attempts compose the same ticket and slot proof with
the executable budget charge. A commit and a terminal rejection both
cost one unit. Only a commit owes a notification. A blocked operation
or a quota deferral leaves the ticket word and the array unchanged.
The check takes the entering quota as an input and the source test
checks the charge occurs before any callback.

Cancelling a suspended offer withdraws its own observer without
touching the payload array. A prior detach owns that observer instead.

For an open mailbox the liveness argument assumes eventual service of
blocked conditions, fair detach and repoll, and finitely many races lost
to other senders. The exclusive receiver cannot lose a published value
to another receiver. A second theorem after closure needs only fair
service of the final notification and repoll. A sealed mailbox returns
all previously accepted values before reporting end of stream. These
claims apply to a non-cancelled operation. No fairness is promised to a
sender racing an unbounded stream of competitors.
