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
| A stale ticket cannot remove or replace another waiter; both rows refine numbered sequences through promotion | `Table::{lines,put,put_alone,remove,take_all}`, `Registration::drop`, `Operation::leave` | Proved: both row representations, promotion and stale-ticket preservation before long-number exhaustion. Tested by `a_table_is_two_plain_rows`. Open: binding tickets to the right source and side across migration. | Cancel an unrelated wait or divert a wake. |
| A stale key cannot wake, read for or remove a replacement source | `Driver::{add_with_limit,deliver,remove_with}`, `Io::unregister` | Proved: key separation before a full period. Generation boundary tested. Open: slab ownership, lifetime and lookup through delivery. | Interfere with another connection after slot reuse. |
| Refusal or driver close wakes every live waiter on both sides | `Io::enter`, `Driver::close`, `Readiness::{set,edge}`, `Woken::wake` | Proved: `report` forwards both selected batches. Tested: hostile refusal, shutdown, migration. Open: enumerating all sources and running deferred callbacks. | Keep tasks and their resources alive after failure. |
| At most one call per registration, never under a lock | `Readiness::{edge,wait,wait_alone,leave}`, `Table::take_all`, `Woken::wake` | Proved: exact transfer at unlock and ordered sink calls. Tested: order, replacement and panicking drop. Open: actual sink, destructor and callback behavior under driver locks. | Amplify wakes or block the driver by reentry. |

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

`numbered::{initial,issued,step}` checks induction on the compiled mutations.
Each row is an ordered sequence of numbered values with a high-water mark.
`lines` promotes **both** rows without changing either sequence or mark.
`position` relates the remaining deque iterator to the unexamined suffix;
the prefix contains no match. `put` replaces just the matching position or
appends with a new number. `put_alone` replaces only the tail, keeping any
earlier forgotten registrations. `remove` returns just the named entry or
changes nothing. The opposite row is preserved, even on promotion.

A detached ticket stays absent through every step: it cannot remove anything
and a new wait using it must append. This assumes the same source and side,
no long-number exhaustion (`Number::next` saturates at `u64::MAX`) and no
issued ticket for the reserved inline `u32::MAX`. The last condition follows
for fresh inline tickets from `stored`; an unticketed wait can reuse the
sentinel. Controls break promotion, the reserved number, search, replacement,
withdrawal and both counters. No table operation relies on a count-only stub.

The pinned vstd provides `NonZero::new/get`, integer saturation and the
immutable deque iterator's `remaining`, but not `NonZero::saturating_add` or
`VecDeque::iter_mut`. The checked implementation uses those specified forms
and swaps values in place. Promotion reserves one entry for a populated
inline row and zero for an empty one, as observed with the previous collect.

## What happens under the source lock?

`edge` records the selected row **before** removal. `settle` preserves the
entire table, and the returned `Woken` has exactly that snapshot's values in
order. No lock is taken when the report sees no WAITING; this yields an empty
batch. `report` distinguishes an unselected side from a selected empty batch.
The `Woken::wake` loop records the sink arguments: the prefix already sent
plus the remaining deque equals the input throughout. Each position goes to
the sink once on normal return, even when two positions hold equal wakers.
The callback must accept every value. Controls discard the batch after
unlock, skip writes on close, reverse the order or drop instead of forwarding.

This is a transfer proof, not a proof about arbitrary callback effects or
unwinding. In `Driver::deliver`, `set` supplies a vector push, **not** a
waker call. The driver drains it after leaving the source lock. `close`
collects both directions for later execution; refusal in `Io::enter` uses
`task::call` directly after `add` returns. Those adapters are reviewed and
tested. A call here means a sink invocation, not successful task service.

## How long is a driver key distinct?

`delayed_event` composes [production key rules](../crates/ritsu-core-proto/src/source/key.rs).
For any 24-bit slot and valid generation, packing excludes the bell, lookup
recovers that slot and matches the original generation. The loop invariant
tracks the initial generation plus the number issued since, subtracting one
period if necessary. For every positive distance below 2^40 − 1 allocations,
the delayed key fails the generation check even if the slot recurs. Controls
repeat a generation, truncate either field or allow an older event.

This is not unconditional non-reuse. At one full period the bit pattern can
repeat. Both `deliver` and `remove_with` check the generation under the
source lock. Delivery now calls `set` under that lock without cloning a source.
The lock order is fetch, sources, waiter table. A sink there may only move
wakers into the batch. Neither this call discipline nor a bound on how long
a worker retains an event follows from the arithmetic.
