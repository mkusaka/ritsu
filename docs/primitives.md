# Native waiters and owned permits

The [primitives](../crates/ritsu/src/primitives.rs) module accepts any Rust
waker. It needs no executor or background thread. The existing
`ritsu::sync::Semaphore` remains the async-lock adapter for compatibility.
Use `ritsu::primitives::Semaphore` for an owned permit.

| Operation | Subscription | Signal retained without a waiter | Cancellation |
| --- | --- | --- | --- |
| Event::listen | At call time | None | Unregister one listener |
| Notify::notified | First pending poll | One coalesced signal | Forward a selected signal or merge with a buffered signal |
| Semaphore::acquire | First pending poll | All available credits | Remove an unselected waiter or return the grant |
| Parker::park | Blocking call on one consumer | One coalesced signal | A timeout consumes a signal only if observed under the lock |

Event broadcasts detach the entire current listener map under the mutex.
A subscription created during callback execution belongs to the next batch.
CancellationToken combines the event with a sticky atomic flag. It subscribes
before rechecking the flag, covering cancellation between the initial check
and the subscription. Mailbox readers and writers similarly recheck their
condition after subscribing.

Notify and Semaphore use the same internal FIFO wait queue. Monotone
128-bit tickets index an ordered map, with logarithmic registration and
removal. A ticket is never reused. Identity exhaustion panics before wrapping.
A pending poll replaces the previous waker. Granting removes the oldest ticket
under the mutex. A future whose ticket has disappeared exclusively owns the
grant, even if its callback has yet to run. A concurrent new caller cannot
steal that grant. Waker clone, wake and destruction occur outside the mutex.
The callbacks are assumed to complete normally. Progress requires polling
or dropping selected waiters.

## Verification boundary

The semaphore invariant is `free + reserved + owned = capacity`. Reserved
counts removed tickets awaiting observation or redelivery. The
[permit proof](../crates/ritsu/proofs/permits.rs) checks the production
`release_credit` decision and verifies conservation on observation,
permit return and cancellation of a selected waiter. Returning one credit
implies free is strictly below the machine maximum, even at maximum capacity.
Notify also uses the decision after checking for a buffered signal, but
the fixed-capacity invariant applies only to the semaphore.

The proof assumes accurate counts, exclusive ownership of the returned credit,
and zero free credits while waiters exist. It does not verify the ordered map,
Rust destruction, lock synchronization, or notification delivery. The
[tests](../crates/ritsu/tests/primitives.rs) exercise replacement, withdrawal,
FIFO handoff, callback reentry, capacity boundaries and racing cancellation.

```sh
.tools/verus-x86-linux/verus crates/ritsu/proofs/permits.rs
cargo +stable nextest run --locked -p ritsu --test primitives --test sync --test mailbox
```
