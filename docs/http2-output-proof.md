# HTTP/2 output: what a flush covers

| Obligation | Production functions | Before this work | If it fails |
| --- | --- | --- | --- |
| Preserve the ordered byte suffix across every short write, stall, error and cancellation | `Wire::{send,data,attempt,write,flush,fail}` | Codec steps proved; scalar and vectored driver replays tested | A peer can see duplicated data or another stream's bytes under the wrong frame header |
| Only a covering flush permits terminal success; close, reset, expiry, shutdown and drop settle pending work once | `Driver::{select,receipts,input,run}`, `Slot`, `Endpoint::send_piece`, `Mail::close`, `Stream::drop` | Receipt trace and bounded slot race tested | A reset or stalled peer can induce false success or strand a handler |
| Conserve server, connection and output reservations through rollback, shrink, page transfer and destruction | `Budget::reserve`, `Charge::shrink`, `State::{install,push,read}`, `Command::piece`, `Drop` | Per-address arithmetic and refund step proved; RMWs and drop bounded or tested | A peer can exhaust shared capacity or evade a limit |
| Debit exactly the selected DATA once, never on retry | `Driver::select`, `Stream::load`, `Streams::{queue,writable,commit}` | Scalar debit proved; split-window replay tested | A peer can stall siblings or receive more than granted |

The [handler contract](http2-api.md#handler-contract) distinguishes nonfinal
acceptance from a terminal receipt. The latter requires a successful local
flush, not a peer acknowledgement. Try the synchronous production transitions
and their composition in Verus. The transport must accept exactly the reported
prefix and nothing on Pending or error. Test the real async and drop paths;
do not infer callback delivery or progress from a safety proof.

## Driver link obligations

| Property | Functions | Starting evidence | If wrong |
| --- | --- | --- | --- |
| A live queued suffix admits exactly the selected debit | `writable`, `commit`, `credit::select` | Separate proofs; trait assumed | A peer can stall a sibling or trigger a failed assertion |
| Legal append and bounded positions survive short writes | `Codec`, `Batch`, `attempt` | Adapter tested | A peer can induce duplicate bytes or false receipts |
| One release per shared reservation | `Counter`, `Charge::drop`, `read_chunk` | Refund event proved; destructor invocation tested | Shared capacity can be exhausted or overbooked |
| Closed or covered survives unlocking | `Slot`, `send_piece` | Guard transfer proved under the same-mailbox await contract; reuse tested | A reset can yield false success or strand a sender |

## Ordered prefix

[Production steps](../crates/ritsu-http/src/h2/output.rs) and the
[proof root](../crates/ritsu-http/proofs/h2_output.rs) use the invariant
`selection = accepted ++ codec.pending ++ tail(first) ++ tail(second)`.
An absent slot contributes nothing. Each other tail is the remaining header
followed by the owned command range `[pos,end)`. `data` proves all nine
header bytes against `wire_header` and preserves an earlier slot. Each
selection extends the sequence and the absolute count by the same amount.
`attempt` offers exactly these five slices (at most 49,179 bytes) and
proves that the new suffix is the old suffix minus exactly the reported
prefix, including zero progress. `split` applies twice, once between
frames and once inside the first segment. The second slot stays in place
even when the first is gone. `poll` composes this
with `flush`: the successful frontier is monotone and never above accepted.
The final best-effort GOAWAY now also advances by its actual short count;
there is still one write attempt and no retry on terminal error.

`Batch` is the concrete `Codec`. The [shared frame contracts](../crates/ritsu-http-proto/proofs/support/h2_frame.rs)
check the nine encoded bytes, not an uninterpreted header. `begin` requires
an empty suffix; `gather` runs only during collection before a write, with
no chained body and at most 8,192 bytes pending. `batch_cut` proves this
permits a first send or an append, never an append to local SETTINGS or a
partial write. Once a payload is present only another large DATA selection
can extend the batch and a full pair rejects every append. `input_cut` preserves the output across reads and adds one
ACK debt per decoded SETTINGS. An ACK selection requires and spends one.
The control queue must match that debt and supply legal IDs and payloads.

`positions` starts at the 21-byte preface. It maintains the selected and
flushed frontiers and reserves 16,393 bytes per remaining selection, not
per write. A trace of T turns fits when `21 + 16393 * (32*T + 1) <= u64::MAX`;
the extra frame allows a final GOAWAY. This is an induction over driver
cuts under the [transport contract](tcb.md#http2-driver-replay), not a
lifetime limit enforced by the async loop or a proof about infinite traffic. The replay manifest compiles these
same sources, but the coverage scanner treats `cfg(any(test, feature = ...))`
as test-only; `no-production` records that distinction.

Run `python3 scripts/run-proofs.py --fresh crates/ritsu-http/proofs/h2_output.rs`,
`bash scripts/h2-output-control.sh` and `cargo +stable test --locked -p
ritsu-http --lib h2::`. The substitutions change production bodies only;
two separate controls check false conclusions about the outcome.

## Driver links

`scripts/http-links.py` checks these production bodies with the awaits and the
foreign calls replaced by models, and requires each listed wrong edit to fail.

| Template | Checked |
| --- | --- |
| [wire](../crates/ritsu-http/proofs/support/link_h2_wire.rs) | The write adapter accepts a prefix of the five slices, relying on a precondition of `Transport::write`, which `attempt` proves: no head is offered without its body. A DATA frame that spans reads holds exactly its own bytes, and what follows it leaves the page. End of stream and read errors are errors. A pending write or flush reports no progress. `fail` sends at most one GOAWAY and never inside a committed frame |
| [mailbox](../crates/ritsu-http/proofs/support/link_h2_mail.rs) | A command owns one charge for its bytes. Queued, slotted and active response bytes stay within 32 KiB, and a written command returns its bytes once. A stored DATA frame extends the unread bytes exactly; a refused store leaves no page and no read offset |
| [delivery](../crates/ritsu-http/proofs/support/link_h2_delivery.rs) | DATA reaches only the row of its key. A refused store sets the credit and resets at most that stream; that a live stream is reset rests on `discard_data`. Written pages return their bytes to their own streams, also when two writes merge. The returned credit is handed to one grant and cleared; a joined task releases the seat of its own row only |

The models take one thing each from their foreign side: the stream accepts the
prefix it reports, a mailbox lock gives exclusive access, and `routes` and
`output` keep the contracts of the output root. Pinned as text only, not
verified: the gather loop and vectored call, the order of the collected frame in
`next`, new-mailbox and endpoint identity, receipts, window consumption, the
admission gate, the clean-end conditions, two refunds, the other places that
owe the connection credit, both callers of `joined` and the arm of `collect`
that retires a row. The delivery model assumes that live rows have distinct
stream IDs, and the task count drops inside `join_next`, which is trusted.

## Terminal command

[Locked queue](../crates/ritsu-http/src/h2/locked.rs) contracts place the
terminal command after all earlier pieces. Each successful dequeue removes
just the first command. Close returns all remaining owners, empties the
queue and leaves the [slot](../crates/ritsu-http/src/h2/slot.rs) closed even
on a late flush. `take_covered` consumes the driver's end offset once, only
at or below the flush frontier. `abandon` checks close before selection;
`settle` checks any number of transport polls after selection, with a close
before or during settlement and forced teardown at the final cut. It proves
success implies coverage and that the driver cannot claim the end again.
`select` writes the receipt at the command's own end. `paired_receipts`
keeps one such offset while selecting another terminal command and polling
the transport. It checks both calls of `take_covered`: a flush between the
ends releases just the first, regardless of how much of the second header
has been accepted.

`publish_cut` records the first resolution under a per-mailbox ghost map
authority, keyed by the stream including its connection epoch. A persistent
point records either closure or the end and covering frontier. `recheck`
agrees that point with the authority at a later observation: no more
Pending, and success requires coverage. `late_close` preserves the fact but
makes the read fail. `settle` now uses these operations at the final cut.

`locked::enqueue` returns the mailbox borrow only for a terminal send.
`Endpoint::send_piece` keeps it in the cancellation guard. Under the lock,
`locked::finish` returns that borrow again on Pending, fails on Closed and
allows success only on Flushed. It adds no lock, wake, allocation or future.
Nonfinal success still means queue acceptance, not a flush.

`submit` binds the command bytes, stream key and resolution authority to a
persistent ticket. `release` seals the slot and the two tracked authorities;
`acquire` agrees the ticket with the journal. The journal records the selected
end once and records close separately, even if publication won first.
`terminal_command` now covers both direct acquisition by the driver after
publication and an intervening stale signal. In the latter case `after_wake`
checks the production decision and restores the same resources. The first
wait relies on a single endpoint waiter and a stored signal on early flush
or close; [counts](http2-native-turns.md#first-receipt-check) are not a wake proof.
`first_relock_after_close` derives error from the persistent close point,
without requiring that the new slot is Closed. This holds at any subsequent
observation, including the first. `settle` repeats the pending path across
short polls; `abandon` checks close before dequeue.

The [same-mailbox await assumption](tcb.md#http2-driver-replay) connects that
transfer to `MutexGuard` and the suspended future. The [std contract](../crates/verus-memory/proofs/support/std_specs.rs)
alone gives `protects`, not the identity of the returned resource. Notification
is not evidence of progress or coverage. `receipt` is nonconsuming; callback
delivery and implicit destruction still require the adapter. The [driver
history](#driver-row-reuse) checks dispatch and which owners leave the deque.

`seeded_terminal_relock_after_reset_close_or_exit` exercises 36 schedules:
reset, close or driver exit while queued, after a short write, after acceptance
without flush and after publication before repoll, with extra notifications.
After retirement it keeps the old future through a successor's successful
send in the same driver storage. A reset after a published flush need not
retract it. The four focused controls reject success on Closed, coverage a
byte early, dequeue of a successor and loss of the terminal borrow on Pending.

## Driver row reuse

The driver can still owe a receipt after the protocol has retired the ID.
[Production routes](../crates/ritsu-http/src/h2/routes.rs) operate on the
same `VecDeque` and row fields as `Driver`. `receive` in the [history
proof](../crates/ritsu-http/proofs/support/h2_routes.rs) calls `Streams::receive`:
both admissions exceed the previous protocol high-water mark, including
IDs retained only by the driver. No second table or generation is needed.

`follow` watches any one admitted row over arbitrary finite sequences of
fresh admissions, rotations, indexed removals, full-key cancellations,
resets and exit. A reset for a protocol-retired ID removes the driver row
only while a receipt is outstanding. `tracks` retains the row or its unique
removal, not its position. Lookup by ID fails after removal even if later
admissions reuse the index. `keyed` additionally compares the epoch.
`completed` connects `output::finish` to `written`: a late split owner cannot
replace another row's command. `teardown` removes the original sequence in
order down to the empty deque. Rust runs the destructors, not Verus.

`terminal_command` runs one history while queued, looks up the issuing key,
and passes the row's own fields to selection. `terminal_grant` also accepts
an arbitrary earlier command prefix and an occupied batch if the final
fragment fits. A second history follows the selected end. Removal on either
side runs `locked::close` and checks the sender's first relock. Otherwise
`settle` checks short polls, cancellation and a publication race: `claim`
returns only that mailbox and only once the flush covers that end. Success
requires the ticket's bytes through its last frame, not a sibling's flush.
The proof composes serialized cuts; it does not verify async lowering, the
transport or that Rust calls Drop. See the [assumptions](tcb.md#http2-driver-replay).

Run the output root and control script above. Nine route controls change the
ID lookup, split destination, epoch check, insertion order, removal index,
pending reset, exit order, final removal and covering flush. The coverage
scanner reports `routes.rs` as `no-production` for the same feature gate as
`output.rs`; the replay crate compiles both.

## One logical outcome

For one admitted driver key (connection epoch and stream ID), the first
of these decisions is final. The result is proof history, not a new field,
notification or public handler result.

| Outcome | First decision while unresolved |
| --- | --- |
| Reply flushed | `claim` consumes the selected end at or below the local flush frontier and sets `finished`, before publishing under the mailbox lock. |
| Reset sent | The driver initiates a local reset: refusal, a reset action or successful local cancellation on collection. This names the outbound decision, not a write receipt. |
| Reset received | A peer cancellation removes the matching key, including a late reset of a protocol-retired ID with an outstanding receipt. |
| Connection lost | The driver exits with the row unresolved, including failure to reserve a required control. |

[The history client](../crates/ritsu-http/proofs/support/h2_outcomes.rs)
starts `lifetime` with `routes::open` and `admit`. Between visits, `follow`
can shift the row, admit siblings, remove the key and reuse its position.
`visit` checks the changing row and the issuing mailbox. It appends every
terminal selection and covered claim, without checking for a previous log
entry first. The selection count equals the sum of the pending receipt and
`finished` bits and is at most one. Once selected, the command is gone and
collection cannot reload it. Join clears only the child. Return and join
are separate requirements for normal retirement after a flush. A refused
launch can already have closed the mailbox and resolved the row before
collection. Every visit preserves the old result sequence as a prefix.
`retire` closes the mailbox and resolves only outstanding work. Every finite
history ending in removal or teardown has exactly one result. An unfinished
live prefix need not have any.

The [stream induction](http2-proof.md#one-terminal-commitment) rules out a
second successful END_STREAM commit. `cleanup` and `routes::cancel` check
that cancelling the locally ended stream appends at most one `NO_ERROR`
reset for the same key; a repeated cancel on the resulting state appends
nothing. After a claimed flush this is upload cleanup, never a second
outcome. Even an error in cleanup does not replace the reply. Before a
claim, the reset code alone does not mean success.

**Limits.** A literal one-frame or one-observation interpretation is false.
`d12_early_success_flushes_before_65_no_error_resets` sees two terminal
frames per ID. `cleanup_and_late_join_leave_one_early_reply` checks the
crossing peer reset before repoll with both join orders. Conversely, in
`close_between_last_write_and_flush_never_reports_success`, cancel the
sender after the empty END_STREAM is written but before flush. The ID is
already stale: the local cancel emits **no** reset and the mailbox reports
failure. A late close can also hide a covered claim from the sender.
`finish` success implies a flushed outcome; a nonconsuming slot read does
not prove the application observes one completion. That needs the actual
future's unique return, resumption and cancellation semantics.

The proofs compose at [driver cuts](tcb.md#http2-driver-replay). They do
not prove the async loop supplies every cut, that the protocol snapshots
form the same history as the queue and transport, that every selected byte
reaches the peer, or that an outstanding row will eventually leave. Run
the output checks above and `bash scripts/streams-control.sh`. The controls
include losing a receipt on join, reloading a finished row, omitting the
flush mark, changing the cleanup code, counting cleanup twice and replacing
the reply at exit.

## Shutdown and control selection

With the driver flag matching the stream stop state, `routes::stop` calls
the [stream stop](http2-proof.md#shutdown-boundary) once
and queues its result. Repeating it neither replaces a pending announcement
nor requeues one already taken. The `receive` proof leaves the driver deque
unchanged after stop. `first` takes GOAWAY before any other work. Otherwise
it alternates FIFO control service with a data opportunity. For any queued
reset at index i, `control_step` checks that `2*i + alternate + pending_goaway`
strictly decreases at each such selection unless that very entry leaves.
Tail appends do not move i. A newly requested stop can add one unit once.
When no grant or DATA is available, `select` falls back to the same checked
`dequeue` without waiting for credit. `reset_passes_a_zero_window_reply`
checks that path through the driver. `d13_one_goaway_before_settings_ack_and_finish_admitted_requests`
checks the encoded cut. Encoding and calling these steps in order are still
[adapter obligations](tcb.md#http2-driver-replay).

These are not unconditional end-to-end guarantees:

- A committed partial DATA frame cannot be preempted. With `pending() > 0`
  and a writer returning Pending forever, `begin` stays false. Even `fail`
  tries the suffix only once and skips GOAWAY if bytes remain. Cancellation
  can discard the queue. No selection rank proves delivery on that transport.
- [One logical outcome](#one-logical-outcome) does not imply one wire event
  or that a handler survives to observe its receipt.
- `expired` checks abort and the inclusive grace boundary at each observation.
  It cannot force another poll. A peer reset need not close a multiplexed
  connection, and a continuing sibling can keep it active. Even on shutdown,
  `run` times out the join loop and returns `tasks.len()`, not necessarily zero.
  A poll that never returns cannot be preempted by abort. A handed-off endpoint
  can retain charges after join. Proving zero handlers, permits, charges and
  frames at return would require bounded service, revocable or scoped owners,
  and postconditions for async destruction and the [actual refunds](#budget-lifetime).
  No such guarantees are assumed. The full-slot grace and drain-timeout tests
  exercise particular schedules only.

A settled disconnect can occur after the driver has published the terminal
flush but before the handler has polled its receipt. Dropping the row at that
cut used to abort the handler, even though the client had the full reply and
connection teardown reported success. The driver now drops the transport
and lets those handlers finish within the existing cleanup limit or until
explicit abort. It then aborts the rest and joins them under a second cleanup
limit, so a handler that outstays the first is not a failed connection. Only one
that blocks its thread can use up both. No handler can wait for the peer
here: the claimed flush discarded the unread upload and woke its reader, and
later sends fail. The driver still cancels immediately on a disconnect with
unfinished replies. `peer_close_after_terminal_write_preserves_only_flushed_reply`
checks those cuts with a single worker; the proofs of receipt publication
and row teardown do not prove handler resumption.

## Paired ownership

`held` counts the full allocation of each command on this stream, not the
selected range. `room` checks a proposed send with the terminal slot empty.
`enqueue` increases storage by the exact command length. Given the live
held count within active, `activate` replaces the previous active count
with held plus the dequeued command, preserving the 32 KiB bound across
queue, terminal slot and active pieces. Slots in the wire are not extra
queue capacity.

For each slot, `advance` transfers exactly its original owner on the cut
that covers its last selected byte. Before then it retains that owner;
afterwards the slot is empty, so no later poll can transfer it again.
`finish` returns a partial grant's owner to the stream. `refund_cut`
chooses either slot, calls `attempt` and `finish`, and applies the
production `settlement::refund` step on whole-command completion. Its
postcondition compares all three refund histories with the absolute byte
cut. The ticket is removed exactly on payment. This is an induction step,
not a proof of Rust invoking the destructor. See the [adapter contract](tcb.md#http2-driver-replay).

## Budget lifetime

[Ledger](../crates/ritsu-http/src/h2/ledger.rs) checks the actual update
closure, three-stage reservation and rollback, shrink and page handoff.
A failed attempt leaves each account untouched or with one matched pair.
On success each participating account has exactly one new charge. A refusal
names its cause: `Output` only after both memory claims succeeded, so a
sender may wait for the queue to drain; `Memory` never touched the queue.
The wake that ends this wait is tested, not proved. Shrink
subtracts only the difference on those same accounts, including when the
new size is zero. A failed output claim now rolls back explicitly through
that step before constructing the Arc owner. The counter order is unchanged.

`account` runs arbitrary reservation and shrink sequences, maintains the
sum of live amounts and returns them in reverse order. `handover` follows
one full charge through page replacement, truncation and the production
`ledger::take`. A partial read changes the offset, not the amount. The
reader receives the original charge, removes just that page, and cannot
get it again. Explicit shrink to zero records one full refund. The split
page replay checks the budget before and after each actual drop, including
while the user still holds both returned vectors. `teardown`
shows zero queued bytes, just the base while the budget exists, and zero
server contribution after the base release. These are per-owner results
under the [counter contract](tcb.md#http2-driver-replay), not an atomic
snapshot or a proof of destructor execution on every path. In particular,
a handed-off endpoint can outlive an empty driver. It still owns charges.

[Refunds](../crates/ritsu-http/proofs/h2_refunds.rs) checks one address at
an arbitrary modification. Start with the base (zero for output). Count
provisional claims until rollback, including a charge in transit to its
owner. Growth adds a fresh contribution, not an in-place increase.
`candidate` calls the production `add`: installing its result appends
exactly that amount and stays within the cap. `replace` and `reduce`
allow any live slot, not just the latest. The actual `shrink` or
[refund](../crates/ritsu-http/src/h2/settlement.rs) debit fits the old
total and leaves exactly the updated sum. Refund records one event per
participating account, even for zero; the slot then has nothing left to
pay. `retry` composes `reserve`, `grant` and `refund`: output pressure
returns no amount, success passes the exact amount and final release
restores the starting contribution. A wake alone grants nothing.

[Owners](../crates/ritsu-http/proofs/support/budget_owners.rs) checks histories
of completed ledger calls, not just a stack of amounts. Start with zero net
contributions above the base. A successful `reserve` gives the returned
`Amount` a fresh map key and a linear vstd points-to token. Failure leaves
that map unchanged. `settle` takes any such owner, checks its authority
and amount, and consumes the token. Shrink reissues it at the same key,
even at zero. Final `refund` removes the key and gives nothing back. Keys
never repeat. The two memory contributions equal the sum over live keys;
queued bytes sum only the output keys. `page` moves the pair through the
production `install` and `take` before settlement. These contracts compose
with other live owners; they do not require other charges to end first.

The reader now calls `release_page`, consuming the tuple and returning only
bytes and offset before unlock. `release_base` checks the final server debit
in `teardown`. The proof of `page` checks the refund *if invoked*, not that
leaving `release_page` executes it. The token is a proof client of the same
ledger functions, not a field of the Rust `Charge`.

The boundary is [Tally and Charge](../crates/ritsu-http/src/h2/charges.rs):
the proof does not bind a physical RMW to a slot or make Rust run Drop.
[Three Loom cases](../crates/ritsu-check/tests/h2_budget.rs) run the actual
reserve, queue, shrink and Drop bodies with Loom atomics, two threads and
at most two preemptions. They race two claims at capacity, reserve against
shrink and holder unwind, and cancel a retry during output release. The
fixture supplies only account fields, not notification or base teardown.
Native `budget_cancel_at_grant` cancels a pending terminal send after wake
and again in a separate run after enqueue but before receipt.
`budget_cancel_at_limit` races cancellation with another reservation and
checks holder unwind and final base release. Normal completion is covered
by `hundred_large_replies_wait_for_output_space`. These are not proofs of
cleanup on all executions. Run `bash scripts/h2-refunds-control.sh` for
slot reuse, stale shrink, double page settlement, a lost offset or base debit,
skipped and duplicate refunds, a one-update-late cap and a fabricated grant.

On the pinned [std atomic specs](https://github.com/verus-lang/verus/blob/fb5279106582f89d3b3124a4650f55c31780443c/source/vstd/std_specs/atomic.rs),
`try_update` is unsupported. Even with no competitor, `AtomicUsize::new(1)`
then `fetch_sub(1, Relaxed)` cannot prove the returned value was 1. A
successful weak CAS cannot prove its return equals the expected operand.
`PAtomicUsize` and the `atomic_with_ghost!` invariant wrapper use SeqCst,
not the production ordering. A per-address Relaxed RMW specification must
link each success to one update, each retry to none and each refund to a
live contribution. Separately, `drop(charge)` is unsupported; even a
checked `Drop` body on a borrowed counter does not give its caller the
post-drop value at scope exit. No assumption was added to bridge either gap.

Minimal failed links (each body separately inside `verus!`, with the vstd
prelude and `std::sync::atomic::{AtomicUsize, Ordering::Relaxed}` imported):

```rust
fn claim(a: &AtomicUsize) -> bool {
    a.try_update(Relaxed, Relaxed, |x| x.checked_add(1)).is_ok()
}
fn release() {
    let a = AtomicUsize::new(1);
    let old = a.fetch_sub(1, Relaxed);
    assert(old == 1);
}
```

The first needs a linearization point for the accepted closure result, not
just a specification of the closure. The second needs the old value and
wrapping subtraction in that address's modification order, so a live token
can rule out wrap at the update. Neither needs cross-address visibility.
With `use vstd::atomic_with_ghost;`, applying
`atomic_with_ghost!(a => fetch_sub(1); ghost g => {})` to `a: &AtomicUsize`
fails with E0609: the std type has neither `patomic` nor `atomic_inv`.

The independent scope-exit probe verifies the destructor but fails the
caller's assertion (one verified, one error):

```rust
struct Debit<'a>(&'a mut usize);
impl Drop for Debit<'_> {
    fn drop(&mut self) opens_invariants none no_unwind { *self.0 = 0; }
}
fn end() {
    let mut n = 1usize;
    { let _charge = Debit(&mut n); }
    assert(n == 0);
}
```

## Credit and composition

Both the first command and gathered successors run the same
[selection](../crates/ritsu-http/src/h2/credit.rs). Given a count within the
active suffix, refusal leaves the cursor and wire alone. Success appends
exactly one frame and records one matching DATA commitment, including an
empty end, or a zero debit for terminal HEADERS. Nonterminal HEADERS take
no credit. A positive coalesced grant produces exactly one WINDOW_UPDATE
for that key and amount. Short writes do not borrow the stream machine.

`terminal_command` composes reservation, publication, dequeue, selection,
`settle` and explicit refund for a terminal command, including empty and
chained payloads. Success implies the transport accepted precisely the old
prefix plus this frame and flushed through its end. This client takes a
full grant. For split grants `fragment` checks the induction step in
`batch_cut`: stripping the nine-byte header and appending the payload to the
prior piece prefix yields exactly the next prefix, or all the submitted bytes
on the final frame. These are adapter contracts, not general driver execution.
The [stream proof](http2-proof.md) now supplies the actual `Streams` and
`Key` to this root. `loaded` establishes the queued length from an empty
row. `suffix_step` preserves it and local openness on surviving keys through
input (including SETTINGS), time, cancellation, grants and other keys' calls.
`writable` returns the exact minimum of that suffix, 16,384 and both windows
clamped at zero. `select` calls it directly; the small-command fast path requires a full
piece, while each paired frame may use a window prefix. The checked assertion follows from the live command invariant, not
an assumed successful commit. A partial commit restores that invariant.
The async caller still has to pair a live key with its own command and
remove it on retirement. No proof here covers dispatch fairness,
clock progress, application callbacks, allocation failure or unwind.

## Connection age

`routes::retire` is the whole rule of [connection age](http2-api.md#limits-that-applications-meet).
Its contract says for each state what a turn does: at the age it queues the notice
and fixes the deadline of the final cut at that tick plus 10 s, and at that
deadline or on the reply to the PING it calls the stream machine's `stop`. No
other state changes anything. `age_cannot_be_postponed` composes two turns
around arbitrary stream machines: after a turn at the age and another a round
trip later the connection is cut, whatever the peer had sent, and the last
GOAWAY names the last admitted stream. The [history](http2-proof.md) of that
machine opens no stream above the cut.

[Source links](../scripts/http-links.py) are not part of that proof. They pin the
text of the driver: the age counts
from the first turn and is set once, only a PING acknowledgement with the
driver's payload is reported as the reply, every turn passes its own tick, the
PING follows the notice, a parked connection wakes for either deadline and an
empty retired connection gets `drain_timeout`. The negative controls of the
proof refuse a final cut that waits for the reply, a deadline one tick longer or
later, and an age that never reaches its last state.
Not proved: that the driver task is scheduled, that the clock advances, and the
end of the connection after the cut, which also needs the stream ages, the joins
and the transport.

## Replay evidence

`pipeline::` counts one write and one wait for 64 bytes, 34 writes
(33 vectored) and 33 waits for 1 MiB, and 10 writes, 61 turns, 100 child
wakes and 1,300 mailbox locks for 100 replies. These are test observations,
not timings. The output root runs in `library-proofs`; `io-controls` calls
[the negative controls](../scripts/h2-output-control.sh) in `io-controls`.
