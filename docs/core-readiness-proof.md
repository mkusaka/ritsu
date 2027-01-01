# New core: readiness and waiter obligations

The [Verus root](../crates/ritsu-core-proto/proofs/readiness.rs) checks
[production readiness steps](../crates/ritsu-core-proto/src/readiness.rs),
not the whole socket operation. In particular, a nonempty row is not evidence
that the right task will wake. The table separates proof from bounded Loom
schedules, native tests and assumptions.

| Property | Production functions | Evidence and open boundary | What a peer could gain if it fails |
| --- | --- | --- | --- |
| A quiet waiter has an observation of empty after the last report, including replacement, cancellation and migration | `Readiness::{may_try,nothing_left,wait,wait_alone,edge,leave}`, `Io::{attempt,place_after,poll_registered}`, `Operation::poll` | Proved: [quiet row and generation boundary](#observed-empty), exact ticketed store at unlock. Tested: both moves. Proved separately: a [marked read](#fresh-read-evidence) cannot wait on cached readiness alone. Open: native driver and poll adapter composition. | Leave a request asleep with data queued. |
| A short transfer cannot hide a terminal event | `Seen::trusts_short`, `is_short`, `split::{poll_read,poll_write,read_append}` | Proved: short-count bound and sticky closed, urgent and broken indications. Tested on sockets and halves. Open: syscall and stream preconditions. | Delay EOF or strand a partial transfer. |
| A stale ticket cannot remove or replace another waiter; both rows refine numbered sequences through promotion | `Table::{lines,put,put_alone,remove,take_all}`, `Registration::drop`, `Operation::leave` | Proved: both row representations, promotion and stale-ticket preservation before long-number exhaustion. Tested by `a_table_is_two_plain_rows`. Open: binding tickets to the right source and side across migration. | Cancel an unrelated wait or divert a wake. |
| A stale key cannot wake, read for or remove a replacement source | `Driver::{add_with_limit,deliver,remove_with}`, `Io::unregister` | Proved: key separation before a full period. Generation boundary tested. Open: slab ownership, lifetime and lookup through delivery. | Interfere with another connection after slot reuse. |
| Refusal or driver close wakes every live waiter on both sides | `Io::enter`, `Driver::close`, `Readiness::{set,report,edge}`, `Woken::wake` | Proved: `report` appends both selected batches and `deferred` calls each deque position. Tested: hostile refusal, shutdown, migration. Open: source enumeration and conversion into `Later`. | Keep tasks and their resources alive after failure. |
| At most one call per registration, never under a lock | `Readiness::{edge,wait,wait_alone,leave}`, `Table::take_all`, `Woken::wake` | Proved: exact transfer at unlock and ordered direct requests for the scratch drain. Tested: order, replacement and panicking drop. Open: driver lock scopes, destructors and panic recovery. | Amplify wakes or block the driver by reentry. |

## Fresh read evidence

The readiness word predicts when retrying is worthwhile; its cached miss
is not a receipt for an attempt in the current poll. The [attempt root](../crates/ritsu-core-proto/proofs/source_attempt.rs)
loads the [production loop](../crates/ritsu-core-proto/src/source/attempt.rs).
At its entry there is no receipt. The loop can consume the need for a fresh
look only in the WouldBlock arm of a call to `run`. That arm creates a
private tracked receipt. On a pending return from `Io::attempt`, a marked
read has the receipt and an unmarked read does not, even if it happened
to call the operation. No previous poll or readiness generation can supply
it. A ready result, including EOF, provides no receipt. Removing the extra
attempt or treating Interrupted as WouldBlock fails verification.

The [projection](../crates/ritsu-core-proto/proofs/support/source_attempt.rs)
abstracts the clock-free mark, error kinds, driver queries, promotion and
wake identity. In particular it does not establish that a native callback
actually reads the indicated descriptor, that the mark survives all wrappers,
or that a successful wait stores the expected waker; the readiness proof
checks registration separately. `poll_until` can defer *before* `attempt` if
its budget is exhausted. That branch self-wakes; HTTP's idle probe disables
that budget. `a_marked_cached_miss_attempts_this_poll` tests an existing miss,
Interrupted followed by a genuine WouldBlock, and restoration of the mark.

The present `ritsu` uses different code (`Attempt::run`, `poll_retry`, and
the non-Linux/macOS fallback), not this loop. On Linux/macOS its ordinary
native poll path attempts or self-wakes; the `retained-readiness` async
shortcut retains a miss only from the subscribe/recheck in the same poll.
These are source observations, not applications of the new proof. The
[caller composition](http-client-proof.md#one-poll-input-check) starts at the
new core's attempt cut and lists the boundaries through HTTP.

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

`reported` checks that an edge adds exactly its signs. `sticky` checks that
no word step loses closure, urgency or refusal, including on counter wrap.
`short_read` composes the size predicate with `Seen::trusts_short`: only a
positive partial transfer below 1 GiB and neither closure nor urgency qualifies.
This says nothing about whether the caller has an eligible stream. A broken
source is checked separately, before the operation.

## What leaves the table?

The guard holds the actual [Table](../crates/ritsu-core-proto/src/waiters.rs).
In the proof, a vstd write handle transfers the exclusive table and both word
views on a successful lock and the matching release. This does not prove the
native mutex, poisoning or unwinding. Its counts are lengths of sequences of
values, not independent counters.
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

`set` now passes the vector explicitly to `report`. `Woken::append` proves
the inline or promoted row extends the vector exactly. There is no callback
under the source lock. `edge_calls` composes the selected read and write
rows with the [scratch drain](../crates/ritsu-core-proto/src/task/requests.rs):
the log grows by the old scratch contents followed by both rows, in order.
The driver releases the source lock before draining; the enclosing lock
scope and source lookup are reviewed, not in this theorem. `end_watch`
proves both reports mark the watch broken and send the two batches in order
on normal return. Readers run before writer detachment. This proves sink
arguments, not arbitrary callback effects or that teardown calls the sink.

`close` uses the same vector proof with both sides selected. Once `Later`
hands its deque to `deferred`, every position earns a direct request on
normal return. The middle step is open: `fn close<W>(v: Vec<W>) -> (q:
VecDeque<W>) ensures q@ == v@ { v.into_iter().collect() }` fails its
postcondition even with the shared collection specs. `VecDeque::from(v)`
fails the same clause. Do not infer delivery through collection, merging,
partitioning or abandonment of a `Later` from the drain theorem.

## How long is a driver key distinct?

`delayed_event` composes [production key rules](../crates/ritsu-core-proto/src/source/key.rs).
For any 24-bit slot and valid generation, packing excludes the bell, lookup
recovers that slot and matches the original generation. The loop invariant
tracks the initial generation plus the number issued since, subtracting one
period if necessary. For every positive distance below 2^40 − 1 allocations,
the delayed key fails the generation check even if the slot recurs. Controls
repeat a generation, truncate either field or allow an older event.

**First alias, proved on the key functions.** At exactly that distance the
same slot **passes**. Change `delayed_event` to `ensures !accepted` and the
readiness root fails `postcondition not satisfied` at `key::matches(event,
live)`. A worker can already have the event in scratch before withdrawal;
forgetting a descriptor cannot recall that copy. Count driver allocations,
not reuses of that descriptor. Neither descriptor identity nor a second
watch adds a discriminator. This is a conditional collision, not a native
replay of a full period. Unbounded isolation needs non-reuse while any
copy survives, or a proved bound on event age.

Both `Driver::collect` and `remove_with` check the generation under the
source lock. Collection calls `set` under that lock without cloning a source.
The lock order here is sources, then waiter table. A sink there may only
move wakers into the batch. Neither this call discipline nor a bound on how
long a worker retains an event follows from the arithmetic.

## Socket removal during delivery

**The prototype cannot hide a movable self-wake this way.** In the
[experimental replay](https://github.com/mkusaka/ritsu/blob/exp/price-of-help/docs/price-of-help.md#socket-removal-during-inspection)
(seed 188, order 3), worker 2 was stopped in a timer destructor. Worker 0
held its task's self-wake after turn 14. Still inside fetch, it cloned a
source for a write event and unlocked the table. Worker 1 removed the
socket. Worker 0 then released the last reference, blocking in the opposite
read waker's destructor before the task reached a queue. Worker 1 found no
work. The missing runnable was not the socket reader.

Here `Driver::look` returns raw events and releases the queue role. With
events, `Shared::work` publishes and offers the movable `again` **before**
`deliver` looks up a source. With nothing to deliver it skips delivery
rather than risk a newly due timer. `deliver` borrows through `set`, so
removal cannot take the table reference during collection. The [local
executor](local-executor-new-core.md) has no stealable work but shares this
second safeguard. The [present core](driver.md#socket-removal-during-delivery)
needed a different fix for forgotten borrowed waits.

`cargo +stable test --locked -p ritsu-core-proto --lib removal_during_delivery -- --nocapture`
runs the [native schedules](../crates/ritsu-core-proto/src/removal_tests.rs).
One self-waking task forces its own thread to deliver a write edge. At
lookup the worker queue already contains one movable task and the remover
cannot take the source lock. It then drops, extracts or closes; a foreign
wait also promotes a private watch. Close is exercised directly, not a
claim that normal shutdown overlaps this look. The read destructor waits
for repoll. Retaining a clone past the lock used to put the last drop on
the dispatcher. Now even that schedule must retire the reader on the
removing thread, for both drop and extraction. These are tests, not a proof of scheduling or a bound
on callbacks. The [`edge_calls` proof](../crates/ritsu-core-proto/proofs/readiness.rs)
covers the [rows and drain](#what-happens-under-the-source-lock), not these
lifetimes.

### Extraction is not driver close

**Reachable in both cores.** A borrowed operation keeps the socket borrowed.
An `Arc` must become unique to extract it; the two non-cloneable owned halves
must match and reunite. Neither rule covers a hand-written poll: the borrow
ends on `Pending`. The prototype's `PollState` keeps a readiness Arc and a
ticket; the present core's keeps a listener. Neither holds the socket. The
same applies after reuniting or taking the last handle. Duplicating a file
descriptor does not duplicate its waiter rows. `into_std` uses `into_inner`;
switching back to blocking mode afterwards cannot deliver a missing wake.

The [shared public test](../crates/ritsu/tests/cases/poll_state.rs)
`removal_ends_both_pending_polls` fills a socket, leaves its peer idle and
keeps both registrations outside the owner. Before the fix extraction gave
0 calls per side in both cores. Now extraction (descriptor still open) and
drop give 1 each. Removal ends the subscription, not the stream: the caller
must publish absence before teardown and check it on repoll (`NotConnected`
in the test). No poll on the consumed socket is possible. Drop the old state
rather than reuse it for another descriptor.

**Final withdrawal only.** `Io::leave` calls `end_watch` after driver removal,
not inside `remove_with`. `Home::remove` notifies both poll queues after
native removal; fallback drops its poll queues after deregistration. Callbacks
run outside driver and waiter locks. Promotion and relocation withdraw a key
but retain the rows; worker shutdown reports closure separately and a later
poll can migrate. In `removal_with_live_registration` a write edge leaves the
reader for teardown. In `removal_after_read_detachment` the batch already
owns it. Neither reaches the replacement. These are injected cuts, not kernel
traces. Run `cargo +stable test --locked -p ritsu-core-proto --lib removal_`.
The `scripts/readiness-proof.py` control reports read twice instead of write.

**Comparison, Tokio 1.55.0.** [`into_std`](https://docs.rs/crate/tokio/1.55.0/source/src/net/tcp/stream.rs#276)
uses [`PollEvented::into_inner`](https://docs.rs/crate/tokio/1.55.0/source/src/io/poll_evented.rs#135)
to deregister. [`Registration::drop`](https://docs.rs/crate/tokio/1.55.0/source/src/runtime/io/registration.rs#253)
[clears and drops the two poll wakers](https://docs.rs/crate/tokio/1.55.0/source/src/runtime/io/scheduled_io.rs#382)
without calling them. Shutdown and final `ScheduledIo` drop wake all remaining
waiters. Ritsu explicitly notifies its independently owned poll states.

**Lifetime, tested not proved.** Before lookup a queued event has a key,
not a source borrow. During collection the slab guard excludes removal.
After detachment the batch owns wakers. Close separately clones live Arcs.
`Registration::at` pins the old readiness (not the descriptor); `Operation`
borrows the original `Io` or holds the moved Arc. In both replays a weak
reference upgrades after extraction but not after dropping the state.
Insert `drop(state.read.take());` before the first upgrade and the read
case fails `old.upgrade().is_some()`. This tests the last owner at one cut.

Even `fn live<T>(at: &Arc<T>) -> (n: usize) ensures n > 0 {
Arc::strong_count(at) }` in `verus!` fails with `strong_count ... is not
supported` on the pinned verifier. A count observation alone would not
prove the history. Missing are allocation identity and a live borrow or
owner through each slab guard, migration and implicit drop, including the
last release. No count axiom was added.

## Observed empty

For a registered waiter with no wake owed, either there is no report on
that side yet, or an operation started after the last report and observed
WouldBlock or a draining partial transfer. It need not be the waiter.
A subsequent report owes the row a visit if it sees WAITING. Until then a
clear using the old snapshot must not consume that report.

**Checked part.** `Half::clear` starts absent. Every successful report CAS
invalidates it, even without waiters. Only a successful clear installs its
actual `Seen` bits. Row edits, detachment and changes to WAITING preserve
it. `quiet_row` proves at every settled nonempty row with no edge outstanding
and a positive report serial that a clear exists and its snapshot, if taken
on this side within the generation window, has the last report's serial.
`nothing_left` checks both CAS success and refusal against its argument.
This covers all positions, not a selected reader. A later report creates a
visit obligation even if another reader clears before the visit. The batch
contains the values still present at detachment, not cancelled entries or
superseded wakers. This proves neither actual callback service nor that the
caller obtained its snapshot before a truthful operation.

**Smallest failing generation distance.** In `delayed_clear` change the
postcondition to `ensures !park` and run the readiness root. Verus reports
`postcondition not satisfied` at `with_waiter(current).is_some()`. The checked
biconditional gives the exact boundary: start on the first report with an
empty row, observe empty, then interpose only reports before the clear.
For every positive distance below 2^27 the clear fails and registration is
refused. At exactly 2^27 the generation repeats and registration succeeds.
No other operation, cancellation or move is needed. This is a symbolic loop
over `after_edge`, `after_nothing_left` and `with_waiter`, not a kernel trace.
An unconditional theorem needs non-reuse or a proved bound on snapshot age.

**Caller review, not proof.** Both clears in `Io::attempt` use the pre-call
snapshot. Interrupted retries, cold tries, budget deferral, and the extra
`poll_registered` probes do not clear. `split` enables the size shortcut
only for TCP, using the offered slices or the actual append space. It depends
on the system honoring that offer and a partial transfer certifying drain;
`poll_io` puts that obligation on the caller. Do not infer drain for urgent
data, passed descriptors, peeks, datagrams or arbitrary callbacks. Closure
and urgency in `Seen` disable the shortcut. Normal accepts, receives, peeks,
pipe and signal reads, writes and zero-time descriptor probes rely on the
requested direction's actual WouldBlock. A callback's own reason to block
is not evidence about the source. In particular `unix::retry` maps receiver
pressure to WouldBlock and separately retries by timer; see
`receiver_pressure_is_not_a_sender_drain` and `packets_wait_for_room_and_keep_their_order`.

**Migration tests.** Promotion keeps the same row and generation.
`promotion_keeps_current_waiters_only` replaces one of three targets off-owner,
cancels another, then checks both survivors. `place_after` instead starts a
fresh history after a closed worker: installing the new watch must report
present state. `successor_watch_reports_data_already_present` writes between
the empty read and installation. `sockets_outlive_their_runtimes` repeats
moves and cancellation. Neither the moves map nor kernel delivery is verified.

## One report without a retry

`Io::attempt` now takes the operation explicitly; the first call, retries
and the post-subscription check in `poll_registered` use the same state.
The proposed invariant was: after this operation observes WouldBlock, every
later report before Pending earns a retry by this operation or a wake for
its current target. A competing drain is **not** either outcome.

Run `cargo +stable test --locked -p ritsu-core-proto --lib attempt_tests -- --nocapture`.
The [native replays](../crates/ritsu-core-proto/src/source/attempt_tests.rs)
inject a read report between the nonblocking read and return of its result.
They use the production poll loops and empty sockets, not kernel delivery.

1. `cold_attempt`: A reads before publication and gets WouldBlock. Publish
   the place, report once with an empty row, then poll B. B reads WouldBlock,
   clears that report and waits. Drop B. A resumes, finds no READY, registers
   and returns Pending. One call of A, zero calls to its waker.
2. `report_after_refresh`: start instead with a `PollState` registered for X.
   Poll with Y. After Y's first read the report detaches and wakes X. B clears
   as above. Y stores a new ticket, but the registration object already exists,
   so `subscribed` remains false. No recheck and no call to Y.
3. `report_across_promotion`: repeat off the local owner. B promotes before
   waiting. The shared watch retains the same readiness, so the old object
   still suppresses the recheck. A later diagnostic report reaches Y in both
   cases; it is outside the failing prefix.

This needs only one report and one intervening clear, no wrap, budget
exhaustion, removal or move. With zero reports there is no debt. Without
that clear READY forces another try; without a prior registration the
hand-written poll rechecks. `report_controls` exercises both alternatives.
The tests now assert the competing observation, the quiet registration and
the next wake. `report_between_observation_and_clear_forces_another_read`
interposes a report without a competing drain and requires two actual reads.

At the successful `Readiness::wait` cut, `Ticket::names` relates the returned
side and number to the current value and the exact `Table::stored` transition
before unlock. Refusal preserves the ticket. Controls ignore the old number
or return the wrong side. This does not bind a ticket to an Arc, promise it
remains live after unlock, or turn an earlier detached target into Y.

## Open compositions and next checks

Direct attempts with Verus `0.2026.12.27.fb52791` reached these boundaries.
The [request contract](tcb.md#waker-identity-is-not-a-call-receipt) does not model task service.

| Open theorem | Where verification stopped | Next step |
| --- | --- | --- |
| Observed empty through both moves | [Generation reuse](#observed-empty) refutes the unbounded claim. `OnceLock::get`, `io::Error::kind` and `Waker` remain boundaries. | Bind each snapshot to its source, side, serial and syscall result; distinguish promotion from a new watch. |
| Correct ticket across sources | `Operation::leave` also needs `OnceLock::get`; `place_after` captures `next` mutably, which the closure verifier rejects. Tickets have no source identity. | Give each live `Arc` a stable ghost identity. Carry it with the ticket, prove withdrawal on the old place before registration on a new one, then check `Registration::drop` against that invariant. |
| No stale source access | `Slab::remove` uses unsupported `mem::replace`; `deliver` and `remove_with` cross a `Waker`-bearing source. The key itself repeats. | Verify the slab free list with swap and an occupied-slot invariant; relate both generation checks to the locked slot. Specify an event lifetime bound or provide a non-reuse design before claiming unconditional isolation. |
| All waiters see refusal or shutdown | `Io::enter` mutably captures `first`; `Driver::close` collects live `Arc`s containing `Waker`. `report` does not establish that every source was visited. | Return publication status explicitly and prove a prefix invariant over the locked snapshot: each visited source owes its two batches to `Later` or has already delivered them. |
| Delivery through the entire shutdown path | The vector and deque proofs stop on opposite sides of `collect`. `Later` can also merge and split queues. | Specify order-preserving collection and carry positions through each returned portion until run. |
| The short-transfer shortcut is sound at each caller | `attempt` cannot yet connect the I/O result to the predicate; the kernel does not certify exhaustion for arbitrary streams. | Track actual offered space through `read_append`, TCP eligibility and an explicit syscall result contract. Retain the Unix passed-descriptor and EOF tests. |

Assumptions: Rust ownership and drop behavior, successful allocation, vstd's
collection contracts, the existing mutex handoff and initialization adapters,
SeqCst visibility, truthful kernel events and syscall results, and terminating
callbacks. No clock is used in the word proof; eventual service, advancing
deadlines where applicable and worker progress are not proved. Loom in
`readiness_check` runs the production readiness and table code against a
simulated inbox, not a kernel, migration or an unbounded weak-memory proof.

Run `python3 scripts/run-proofs.py crates/ritsu-core-proto/proofs/readiness.rs`
and `python3 scripts/readiness-proof.py` with the pinned verifier. The latter
is part of `library-proofs`. Run `cargo +stable test --locked -p ritsu-core-proto
--test readiness --test readiness_check --test sockets --test split` for the
bounded schedules, allocation check and native sockets.
