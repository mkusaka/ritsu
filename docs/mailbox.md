# Experimental bounded async mailbox

`ritsu::mailbox::channel::<T>()` provides seven slots, cloneable senders
and one receiver on targets with 64-bit atomics. It is opt-in by API.
Existing channels and scheduler queues are unchanged.

A mutex protects the payload array and serializes ticket admission,
removal and closure. Each occupied slot corresponds to one entry in the
[ticket FIFO](queue.md) while the channel is live. Reuse starts only
after the receiver has taken the old value. The ticket primitive alone
is lock-free. Even a try operation can briefly wait for the mutex.
No mutex guard survives an await. Notifications and payload drops happen
after releasing the mutex.

- `try_send` returns Full or Closed with the original value. `send`
  waits for space and returns the value on closure. A pending send owns
  its uncommitted value. Cancelling it drops that value.
- `try_recv` distinguishes Empty from Closed. `recv` yields None after
  closure and drain. Cancelling a pending receive consumes nothing.
- `Receiver::close` and last sender drop seal admission and wake waiters.
  Receiver drop also discards all buffered values immediately.

Both asynchronous operations retry after registering an event listener
before sleeping. Freeing a slot wakes all waiting writers so cancellation
of a notified writer cannot strand capacity. Under contention that policy
can cause redundant polls. Waiting writers have no fairness guarantee.

Run `cargo nextest run -p ritsu --locked --test mailbox` for cancellation,
closure, drop and concurrent producer coverage. The Verus proof covers
ticket transitions. The payload and listener protocol is tested separately.
