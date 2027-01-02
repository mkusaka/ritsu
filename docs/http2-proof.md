# HTTP/2 server stream verification

The [Verus root](../crates/ritsu-http-proto/proofs/h2_streams.rs) checks the
production [table and commands](../crates/ritsu-http-proto/src/h2/streams/machine.rs)
and [frame dispatcher](../crates/ritsu-http-proto/src/h2/streams/input.rs).
`Streams::new` establishes `valid`; every mutating operation returns it, even
on error. `base` relates successive states, including both GOAWAY cuts and the
high-water mark. A connection error still ends the history: an error need not
roll back a frame. The proof starts at codec events, not at wire bytes.

| Property | Production steps | Checked evidence and limits | Impact if false |
| --- | --- | --- | --- |
| Live IDs odd, distinct and at most `high`; idle targets above it; at most 100 combined | `new`, `find`, `active`, `head`, `retire_idle`, `remove`, `process` | `table`, `indexed`, `pushed`, `swapped` and `removed_index`. The [byte directory](http2-shape.md#index-and-selection-rules) covers every live slot once in strict wire-ID order. `rank` proves a binary-search miss means absence even after swap removal. | Unbounded state or request aliasing |
| At most one dispatch per ID; no later DATA or command effects on a retired stream | `receive`, `process`, `field_block`, `head`, `data`, `stream_control`, keyed commands | `delivery`, `no_replay` and stale-key postconditions, including cancellation between fragments. A stale discard can still spend connection-wide tiny credit. | Duplicate application effects or cross-request delivery |
| Receive credit conserved and released once | `data`, `consume`, `grant`, `close`, `remove`, `reject`, `discard_data` | `exactly_once`, `payload`, `deletion`, `receipt` and `no_second_release`. Progress by the consumer is not proved. | Memory overcommit or lost credit |
| Request pages preserve the accepted prefix | `push`, `install`, `read`, `take`, `release_page`, `discard` | [Body induction](#request-body-cuts) through arbitrary mixtures of partial reads and owned pages. Lock and notification delivery remain outside. | Duplicated bytes, a missing suffix or false EOF |
| Coalescing preserves pending credit and never defers a grant at zero free credit | `grant_due`, `grant_coalesced`, `grant` | `due`, `coalesced` and `granted` cover each selection, not when the driver runs or a peer reads the update. A remotely ended stream cannot send more DATA. | A peer can stall indefinitely |
| Queued total equals live sum; at most 1 MiB and 65,536 per stream | `queue`, `writable`, `commit`, `close`, `remove` | `changed` and `swapped` prove both sums on the same vector. Successful end commits debit before possible removal. | Bypassed backpressure or underflow |
| Send windows equal initial credit plus grants and SETTINGS deltas minus commits | `new`, `head`, `process`, `stream_control`, `apply_settings`, `apply_window`, `commit` | `ledger`, `adjusted`, `settings_result`, `committed` and `rows` check the deltas for every surviving row. Connection range [0, 2³¹−1], stream range [−(2³¹−1), 2³¹−1]. | Excess transmission or blocked responses |
| Neither GOAWAY cut increases | `stop`, `process`, all intervening calls | `interval` treats the absent local cut as LAST; an installed cut stays installed. | Inconsistent retry boundary |
| Frame costs and control count | `pay`, `process`, `append`, `data`, `reject`, `control`, `control_sent`, `tick` | `cost`, `paid`, `action_slots`, `passive` and, for the upload cancelled when the connection window is used up, `cancels_unread`; at most 128 outstanding. The owner retires one reservation per control. | CPU or control queue exhaustion |
| One bounded encoded field block | `append`, `field_block`, `tick` | 65,536 bytes and 16 continuations. Appending preserves the exact preceding bytes. Decoded fields and allocator capacity are separate contracts. | Retained memory growth |
| No bad index, arithmetic overflow or failed assertion on legal calls | All above plus `settings_written`, `written` | Verus checks the production indexing, casts with guards, progress clocks and loop bounds. The caller supplies nondecreasing time and a positive control count to `control_sent`. | Connection or worker failure |

## Shutdown boundary

Nonincrease alone permits a cut below an earlier dispatch, risking duplicate
work. `shutdown` uses `interval` over arbitrary finite histories starting without a local cut. Both `Open`
and `NotImplemented` record their ID in `dispatched`. That field never
falls, even on removal. `stop` installs exactly the previous `dispatched`,
not `high` (which can include refused IDs). An installed cut stays equal to
that field and never changes. No subsequent admission is possible, even if
the cut is LAST. The [driver](http2-output-proof.md#shutdown-and-control-selection)
checks the pending announcement and the row insertion boundary.

**Peer GOAWAY is different.** `process` lowers `peer_cut`, not `cut`, and
`Driver::input` ignores `Action::GoAway`. In the acceptance fixture, append
`frame(7, 0, 0, &[0; 8])` then `frame(1, 5, 1, GET)` to `setup()` and call
`turn` with `hang`. The assertion `d.tasks.len() == 0` fails (one task).
Stopping admission on receipt would change policy; no local stop or peer
compliance is inferred from that frame. Likewise, cancellation becomes a
local stop when `run` observes it, not concurrently in the middle of a turn.

## From single calls to histories

`post` records the actual return contracts, not another implementation of the
machine. `interval` chains those contracts across an arbitrary number of calls.
`Open` requires a strictly fresh ID. A retired ID is absent and at or below
`high`. Even if it was live when HEADERS arrived, the final CONTINUATION must
look it up again. An absent ID cannot reappear through a swap, a SETTINGS
update, a new admission or a stale command.

`admission` exposes the same high-water fact to the [driver row
history](http2-output-proof.md#driver-row-reuse). The driver can retain an
already retired ID until receipt or join; it need not mirror the protocol
vector's positions or length.

The live held suffix starts after `received − held`. `settled` says a prefix
has passed this boundary or the stream is retired. It stays settled through
new DATA, swaps and interleaved calls. Credit is always split between free,
held and pending, totaling 65,535 per stream and 1 MiB on the connection.
DATA charges the full wire length, returning padding and discarded bytes to
pending immediately. Consumption releases only the new prefix; removal
releases the remaining suffix once to the connection. A grant moves pending
to free, not back to held. This is accounting, not an eventual-consumption
claim: unread bytes can stay held until consumption or retirement.

A coalesced selection is a `Grant` or a `Quiet` step. Unless forced, it
waits for at least half the window (32,768 stream or 524,288 connection
bytes) or zero free credit. Deferral leaves the entire machine unchanged.
At zero free credit even one pending byte is selected, except on a retired
or remotely ended stream. A stream grant leaves connection credit and all
siblings intact; a connection grant leaves every stream intact.

`queued` checks both memory limits and the addressed row before accepting
bytes. `accepted` requires the exact remaining queue for a terminal commit,
including an empty end at zero credit. These are logical byte accounts, not
proofs of the driver's page reservations, mailbox or transport flushes.

`credit_step` counts charges at the wire and returns at the pending counter,
adding back only selected connection grants. A DATA error either precedes the
debit or accounts for the full frame. Starting at `new`, `exactly_once` proves
at every prefix that cumulative charges equal cumulative returns plus the
sum of the live unread suffixes. If the table is empty, returns equal charges.
`interval` prevents a previously returned prefix from re-entering that sum.

SETTINGS adjusts only locally open streams. Completed entries telescope to
the latest initial window. A failing entry may have changed an exact prefix
of the vector; the unvisited suffix still reflects the preceding setting.
The failing adjustment itself does not wrap or change the window.

## Request body cuts

[The consumer client](../crates/ritsu-http/proofs/support/h2_consumer.rs) runs in
`h2_output`. `receive_data` takes the frame type of the production codec.
The two roots have different SETTINGS types, so it copies the four DATA
fields into the table adapter and calls `Streams::receive`. A successful
step charges the wire length. A DATA action carries exactly the observed
unpadded bytes, stream ID and end bit. Conversely `delivery` excludes DATA
from every other frame kind. This does not verify `Wire::next` or the driver
passing the action to the correct mailbox.

For one readable mailbox, `initial` establishes and `cut` preserves
`accepted = seen ++ unread(pages, offset)` and `through = len(seen)`.
This is induction by one arbitrary operation, not a bound on calls. The
[production copy loop](../crates/ritsu-http/src/h2/request_pages.rs) preserves
that suffix even when extending the partially read first page. Direct install
uses the same `append` lemma. `read` delivers exactly the new prefix, leaving
the rest of the destination intact. `take` transfers the front page and its
start offset; the proof ends before the caller drains that prefix. Empty reads
do not advance. A failed reservation in the copy loop clears even a partly
copied frame. At discard or failure, the unconsumed suffix, including any
failed input, is exactly what remains after `seen`. These are terminal cuts,
not permission to reuse a cleared queue with its old offset.

The driver reports `through` at collection, not at every read. Thus held
credit can include delivered but unreported bytes. `cancelled` proves that
successful live `cancel` and `discard_data` move **all** remaining held credit
to connection pending and preserve every other row up to the swap. Together
with `receipt` and `no_second_release`, a late report cannot release it again.
Protocol retirement can precede mailbox discard; a credit return need not
mean the handler has already stopped reading. See the [link assumptions](tcb.md#http2-request-pages).

### Progress limits

- A nonempty byte read waits only on an empty queue before EOF. `readable`
  rejects loss and closure. `take` sets the next-wait hint only on the last
  page before EOF. `read_chunk` clears it before a cancellable wait. A stored
  signal covers arrival before registration; a selected waiter must recheck
  under the lock. `body_notice_survives_cancellation_after_selection` tests a
  real wake followed by cancellation before repoll for DATA, empty end,
  trailers and reset. This is **not** a proof of notification or repoll. On
  the pinned Verus, even `notified.await; *ready.lock().unwrap()` with
  `ready: &std::sync::Mutex<bool>` fails on `Mutex`, `MutexGuard`, `lock` and
  `PoisonError`. The required link is from publication under that same lock
  through unlock, the stored or selected Notify signal and the next poll or
  destructor. A signal alone cannot imply readiness: output shares it.
- Cancelling a read leaves the endpoint usable and cannot discard its future
  bytes. Endpoint drop sets `returned` and signals; it does not synchronously
  run `Streams::cancel`. A live child, outstanding reply or blocked writer can
  delay collection. `retire` checks closure, expiry (including equality) or a
  joined, returned, finished row. It proves the decision when visited, not
  that the driver reaches it. Implicit Drop at every await, join, timer and
  driver service, and peer receipt of grants are not proved.
- **Unconditional sibling progress is false.** In
  `unread_streams_can_fill_the_connection_until_one_retires`, 16 streams hold
  65,535 each and a seventeenth holds 16. At 1 MiB even a forced grant is
  zero. Cancelling the seventeenth returns exactly 16 once and a sibling can
  receive them. Isolation of balances is not a reservation of bandwidth.

## One terminal commitment

`one_end` follows a successful END_STREAM commit through any number of
stream calls. `surviving_output` now supplies both the old suffix proof and
the local end proof: a surviving key keeps its local half across other
streams' calls, swaps, settings and input. Removal cannot reopen the ID.
On the same key no subsequent queue or commit can succeed, including an
empty END_STREAM. This concerns irreversible selection, not delivery.

`cancel` on that key either finds nothing, fails, or requests precisely
`NO_ERROR` on the same ID for the unread upload. A successful call leaves
the key stale. Only the [driver](http2-output-proof.md) knows whether it
has claimed a covering flush. The reset code alone does not establish that.

## Frame budgets

A successful SETTINGS or ACK pays settings; a peer reset pays reset. An error
reset also pays local (not `NoError`). PING pays ping, except that one request
after committed nonempty DATA can clear the probe bit and pay tiny instead.
GOAWAY, skipped frames, grants below 256, late DATA and empty non-final DATA
pay tiny. Priority signals, bad PRIORITY size and discarded or priority-bearing
initial HEADERS pay priority. Other stream errors pay tiny. Header fragments
consume the block limits. DATA consumes wire credit; a zero-byte end can close
the remote half. Grants of at least 256 are not token-limited, including large
grants ignored for a retired stream. The driver's turn bound is separate.

`budget` proves `1000 × successful payments ≤ (1000 + elapsed_ms) × rate`
for arbitrary interleaved payment histories. Reset and local each start at 64,
ping at 16, settings at 8, tiny at 4096 and priority at 256. Neither the
payment theorem nor frame routing bounds wall-clock work.

## Boundary and reproduction

The frame adapter represents a validated payload, grants in 1..=2³¹−1 and
at most 32 ordered settings pairs, including duplicates, with setting 4 at
most 2³¹−1. The adapter's cursor stands for `Changes::entries`, not validation
of the raw bytes. The field callback can return any length, fields or error;
it may mutate the decoder but not the stream table. HPACK decoding, field
validation, retained decoded storage and codec correspondence are not proved
here. Trust successful allocation, Rust and vstd (including the [bounded
reserve contract](tcb.md#http2-stream-allocation-and-codec-boundaries)),
monotone milliseconds, unique epochs while commands survive, and the owner
reserving output, not replaying selections and stopping on connection error.

### Panic checks and the unwind boundary

Verus checks bounds, integer operations and assertions on the executable
paths, including the control retirement and monotone clock preconditions.
`no_unwind` additionally verifies lookup, consumption, grants, the control
counter and scalar credit rules. This stronger signature is **not** proved
through all library calls. Adding it to `remove` and `append` on the pinned
Verus revision `fb52791` reports “cannot show this call will not unwind” at
`swap_remove`, `clear` and `extend_from_slice`. The [pinned vector contracts](https://github.com/verus-lang/verus/blob/fb5279106582f89d3b3124a4650f55c31780443c/source/vstd/std_specs/vec.rs#L175-L213)
provide functional results and the removal index precondition, not those
unwind guarantees. The proof does not assume a new unwind axiom. The same
boundary applies to allocation and the external field callback.

Run `python3 scripts/run-proofs.py --fresh crates/ritsu-http-proto/proofs/h2_streams.rs`
and `cargo +stable test --locked -p ritsu-http-proto --lib h2::streams`.
Also run `python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/h2_output.rs`
and `cargo +stable test --locked -p ritsu-http --lib h2::`.
`scripts/h2-output-control.sh` rejects wrong tail growth, partial publication
on failure, replay of a page prefix, missing progress, waiting at EOF, ignored
closure, false EOF on discard and late expiry.
`scripts/streams-control.sh` specifies 53 production mutations
and five false assertions, including withholding the last byte at a stall
and losing a deferred byte on a forced grant. The negative cases include a second dispatch for
trailers, a second terminal commitment, a wrong cleanup code, DATA on a
missed lookup, lost unread credit, a stale SETTINGS base,
wrong payment, a raised cut, a lost DATA end, cancellation of the wrong key,
a body-only wire debit, control underflow and an
out-of-range index. The padded cancellation
test also exercises real fragment growth and a moved sibling.
