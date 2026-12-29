# New core: readiness and waiter obligations

The [Verus root](../crates/ritsu-core-proto/proofs/readiness.rs) checks
[production readiness steps](../crates/ritsu-core-proto/src/readiness.rs),
not the whole socket operation. In particular, a nonempty row is not evidence
that the right task will wake. The table separates proof from bounded Loom
schedules, native tests and assumptions.

| Property | Production functions | Evidence and open boundary | What a peer could gain if it fails |
| --- | --- | --- | --- |
| No lost readiness after a failed attempt: retry or a covering wake, including replacement, cancellation and migration | `Readiness::{may_try,nothing_left,wait,wait_alone,edge,leave}`, `Io::{attempt,place_after,poll_registered}`, `Operation::poll` | Proved: SC report and clear history, registration gate and lock invariant for row counts. `readiness_check` exercises production steps. Open: retry loop and current waker across places. | Leave a request asleep with data queued. |
| A short transfer cannot hide a terminal event | `Seen::trusts_short`, `is_short`, `split::{poll_read,poll_write,read_append}` | Tested on sockets and halves. Open: syscall and stream preconditions. | Delay EOF or strand a partial transfer. |
| A stale ticket cannot remove or replace another waiter; both rows refine numbered sequences through promotion | `Table::{lines,put,put_alone,remove,take_all}`, `Registration::drop`, `Operation::leave` | Proved: emptiness and whole-row removal in both representations. Tested by `a_table_is_two_plain_rows` and `an_old_number_never_names_a_later_waiter`. Open: concrete storage, freshness and table identity. | Cancel an unrelated wait or divert a wake. |
| A stale key cannot wake, read for or remove a replacement source | `Driver::{add_with_limit,deliver,remove_with}`, `Io::unregister` | Proved: key separation before a full period. Generation boundary tested. Open: slab ownership, lifetime and lookup through delivery. | Interfere with another connection after slot reuse. |
| Refusal or driver close wakes every live waiter on both sides | `Io::enter`, `Driver::close`, `Readiness::{set,edge}`, `Woken::wake` | Tested by `a_waker_that_panics_at_a_refused_source_harms_nobody_else` and `sockets_outlive_their_runtimes`. Open: both batches and deferred delivery. | Keep tasks and their resources alive after failure. |
| At most one call per registration, never under a lock | `Readiness::{edge,wait,wait_alone,leave}`, `Table::take_all`, `Woken::wake` | Proved: settled counts at explicit unlock and no repeat detachment without reinsertion. Tested: order, replacement and panicking drop. Open: individual callback ownership and lock scope. | Amplify wakes or block the driver by reentry. |

## Which reports can a clear consume?

`Half::serial` counts **all** successful report exchanges, including those
that skip the table. `kept` checks every successful SeqCst CAS in `change`:
only reports increment the serial, only matching clears advance the drained
position, and READY is exactly `drained < serial`. An announcement or removal
preserves both positions. Failed CAS attempts do not update the invariant.
No word step cancels an outstanding obligation to visit the table; taking the
row under the lock retires that edge's token.

`newer_report` compares two cuts on one side of one source. With at least one
but fewer than 2^27 intervening reports, even across counter zero, the old
snapshot cannot clear. If no later drain covered the report, a new waiter
cannot successfully announce either. This is a safety result, not a promise
that a particular operation runs: a competing reader can drain the socket.
[Controls](../scripts/readiness-proof.py) include passing today's word instead
of the attempt's snapshot into the clear and omitting the report increment.

## What leaves the table?

The guard holds the actual [Table](../crates/ritsu-core-proto/src/waiters.rs).
Its counts are lengths of sequences of values, not independent counters.
`take_all` returns the exact sequence, empties just that row and preserves both
last numbers. In `Many` it moves the entire numbered deque, not a copy.
`detach_both` composes two opposite-side takes and a repeat without an
intervening registration. This checks the batches at a fixed cut, **not** an
atomic two-sided runtime close. Controls discard the inline or promoted
batch, swap the wrong deque or report a singleton as empty.

The existing count contracts for `put`, `put_alone` and `remove` are still
assumptions. Direct verification rejected `NonZero::saturating_add`, the
`Option::IntoIter` used by promotion and `VecDeque::iter_mut` in replacement.
The terminal iterator in `Woken::wake` also lacks a Verus specification.
The sequence comparison test includes short-number exhaustion; it cannot
establish freshness at `u64::MAX`, where `Number::next` saturates.

## How long is a driver key distinct?

`delayed_event` composes [production key rules](../crates/ritsu-core-proto/src/source/key.rs).
For any 24-bit slot and valid generation, packing excludes the bell, lookup
recovers that slot and matches the original generation. The loop invariant
tracks the initial generation plus the number issued since, subtracting one
period if necessary. For every positive distance below 2^40 − 1 allocations,
the delayed key fails the generation check even if the slot recurs. Controls
repeat a generation, truncate either field or allow an older event.

This is not unconditional non-reuse. At one full period the bit pattern can
repeat. `deliver` checks a live entry and clones its `Arc` under the source
lock. `remove_with` decodes only the slot and relies on the caller owning the
registration. Neither ownership nor a bound on how long a worker retains an
event follows from the arithmetic.
