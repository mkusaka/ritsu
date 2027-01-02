# WebSocket proof obligations

| Property | Production path | Evidence | If it fails |
| --- | --- | --- | --- |
| Respect both data limits and account for the entire live partial message | `Decoder::new`, `decode`, `advance`, `finish` | Inductive invariant for successful calls, including incomplete text and intervening controls | A peer can exhaust memory |
| Reject RSV, unknown opcodes, wrong mask side, fragmented or long control, nonminimal or overflowing length and wrong continuation order | `read_header`, `header` | Ordered first error, all earlier pending prefixes, admission, charge and header resumption proved | Peers disagree about boundaries |
| Same events and first error for any partition | `decode`, `advance`, `payload` | Proved for arbitrary lists of pieces. Successful drains consume the full input; `Err` has no count | A peer splices, duplicates or suppresses events |
| XOR at every offset, ordered append and inverse | `turned`, `apply_mask`, `extend_masked` | Proved assuming the [whole-block append contract](tcb.md#websocket-mask-append); in-place and tail proved directly | Payload changes across a split |
| Exactly complete UTF-8 at FIN, reject impossible prefixes immediately | `Utf8::push`, `is_complete`, `Partial::append`, `finish`, `parse_close` | Proved transitions under checked std conversion, including split equivalence on arbitrary fragmented traces | Invalid text reaches an application |
| No further frames after close | `Decoder::decode`, `Encoder::encode` | Proved for the codec. Session queues and close reply outside this claim | Data crosses shutdown |
| Opposite roles recover legal messages in all three length forms | `Encoder::encode`, `Decoder::decode` | Proved for final and fragmented text and binary messages with interleaved ping and pong | Peer receives different data |

## Session obligations

| Property | Production functions | Current evidence | If it fails |
| --- | --- | --- | --- |
| Ordered accepted data, exact suffix after every write or cancellation | `Outbound::queue`, `load`, `sent`, `Chunk::step` | `history` and `interleave` prove byte conservation at cuts; transport cancellation tested | A later frame can corrupt a partial frame or replay data |
| Same payload, oldest displaced only on overflow, bounded reply work | `Outbound::apply`, `load` | Proved from decoder event through FIFO replacement and encoding while open; service conditional | A ping flood can exhaust memory or suppress a reply |
| First close wins, status-only echo, no later data, terminal outcome | `start_close`, `apply`, `halt`, `phase`, `receive` | Proved latch, reply and outcome order; termination conditional on serviced cuts | Data crosses shutdown or a connection stays live |
| One port, restored on cancellation with wake owed to waiters | `Shared::lease`, `Lease::drop`, `has_residue` | Arbitrary transfers and wake requests proved; actual drop and wake delivery tested | Concurrent writes or a stranded half |
| A single budget per wait, including keepalive | `Chunk::send`, `wait_for_input`, `Link::wait`, `finish`, `wait_for_server` | Deadline selection and retention proved in ticks; timer registration and polling tested | A peer can retain a connection indefinitely |

### Session links

`scripts/ws-links.py` puts
`Outbound::{stopped,has_room,queue,queue_checked,load,load_owed,sent,first_flush,halt,end,arm_close,start_close,apply_control}`
and `Inbound::{checkpoint,step,received}`, and the poll of
`ritsu::coop::yield_now`, with foreign calls replaced by models, into
[a template](../crates/ritsu-ws/proofs/support/link_outbound.rs) over the real
frame queue, chunk, shutdown, waits and decoder, and requires 35 wrong edits
to fail. It shows that a message is queued behind everything accepted before it
or not at all, that nothing is loaded over an unsent suffix or an unfinished
flush, that a completion moves the cursor by what the stream took, that a stop
abandons unscheduled frames and keeps its first reason, that both kinds of
close start the close limit, and that the time of a message starts at the read
that left it unfinished, never moves while it stays unfinished and ends when
the decoder is idle.

For the turn bound it shows that one step offers the decoder at most 16 KiB,
moves on or leaves the open phase, and adds at least what it took and did not
turn into payload to the turn's count; that the checkpoint before a step yields
and starts a new count once it reached 16 KiB, and spends budget every time;
and that a poll of `yield_now` is pending once, only after it woke its task.
So a connection with input left gives up its turn and asks to be polled again.
That the executor then polls it is not part of this link, and neither is
elapsed time.

Premises: a server's key list stays empty (encoding only takes keys, which the
contract of `append` does not repeat), the unread offset stays within the
input, and buffers are at most `isize::MAX` bytes long. `step` assumes an
unfailed decoder in the open phase and preserves that: a decode error records a
failure that leaves the phase. That no caller decodes after it rests on the two
pinned open-phase checks. The projections model `&mut bytes[..end]`, the length
of a message and `mem::take`, write the derived equality of `Role` as a pattern
and drop the diagnostics count from the yield. The script also pins as text the calls around
`Chunk::send` and the one poll of a flush, the checkpoints before both callers
of `step`, the port lease, listener order, roles and limits. None of this runs
the async loops.

### Suspension boundaries

The following extends the cut proofs; it does not identify a generated
future's suspension points with the cuts. No new future or buffer is needed.
See the [operation inventory](protocol-cancellation.md#websocket).

`poll_cut` projects the actual `Chunk::step` choice and `Whole::step` commit
callback. The modeled transport gets exactly the remaining bytes, or a flush
when none remain. Pending advances neither the chunk nor delivery; a positive
short write commits its exact prefix and a successful flush records delivery.
Controls flush instead of writing, replay the original prefix, or discard the
completion before committing it. Adjacent source cuts pin the two pumps'
commit-before-checkpoint order. The [poll replay](../crates/ritsu-ws/tests/write_order.rs)
starts with a full queue, drops each pending poll of a two-frame send in whole
and split form, then resumes using `accepted()`. It checks the complete wire
and the two flush boundaries. Repeated timer/interrupt races and arbitrary
split waiter schedules are not proved by this replay.

| Operation | Checked production step | What still prevents the end-to-end claim |
| --- | --- | --- |
| Cancel a send | `history` now calls `Frames::next`, as does `Outbound::load`. While live, a suffix **or an outstanding flush** forces Resume, even with queued work. Only a done chunk with work selects Load. | Both pumps must call `sent` exactly once for each completed write before suspension. Pending or interrupted I/O must consume nothing. A stop may abandon the suffix. |
| Split writers | `interleave` transfers the writer and its exact cursor together. | `Lease::drop` must run on cancellation, restore under the same mutex and signal after unlock. A forgotten future need not drop. |
| Automatic replies | The same resume gate protects the entire loaded batch; an idle result excludes pending replies. `history` checks the FIFO and first close. | Delivery requires continued service and a working stream. Unconditional retention is false: 17 pings before loading evict the first, and a stop may discard replies. |
| Close and wake | `watch` checks the receiver's `stale` test and arbitrary completed `signal_change` steps. If the recheck permits sleep, later differing limits require at least one changed broadcast request. | The listener must be installed before the recheck, and each unlock followed by its notification. A paused notifier, missing repoll or absent peer with no deadline prevents unconditional progress. Sender close also requests residue directly; it does not itself drive the receiver. |
| Cancel a read | `Inbound::step` and the `receive` client call `Decoder::buffered`. From any valid offset, success commits exactly the decoded prefix, preserves the suffix and bounds held and delivered bytes under unchanged limits. Failure latches without advancing the offset. | `Input::read` must preserve unread bytes and the same decoder across Pending and drop. `cancelled_reads_keep_the_fragment_charge_and_one_reply` tests cancellation byte by byte up to a 1009 refusal with an intervening ping. |

On the pinned verifier, each of these single polls fails its postcondition
(`use vstd::future::FutureSpec;`). `cursor` is an uninterpreted observation
of bytes transferred, `registered` of a live listener. Even before relating
an operation to the stream or identifying the waiting task, the future laws
supply neither observation. See also the [implicit drop and timer probes](#shutdown-and-peer-waits).

```rust,ignore
uninterp spec fn cursor<F>(f: F) -> nat;
fn attempt<F: Future<Output=usize> + Unpin>(io: &mut F, cx: &mut Context<'_>) -> (p: Poll<usize>)
    requires old(io).obeys_future_laws(),
    ensures p is Pending ==> cursor(*final(io)) == cursor(*old(io)),
{ Pin::new(io).poll(cx) }
uninterp spec fn registered<F>(f: F) -> bool;
fn listener<F: Future<Output=()> + Unpin>(event: &mut F, cx: &mut Context<'_>) -> (p: Poll<()>)
    requires old(event).obeys_future_laws(),
    ensures p is Pending ==> registered(*final(event)),
{ Pin::new(event).poll(cx) }
```

### Flush loops end

Both flush loops once ran until nothing was pending, and a peer whose pings
arrived faster than the loop wrote the pongs kept `send` from returning. They
now stop after two flushed chunks. The [session links](#session-links) hold two
clients of the production `load_owed`, `load` and `sent` with a `decreases`
measure. Each write or flush may have any result.

- The split sender's loop ends, also if the receiver queues answers between its
  turns. The measure is the chunks still owed, then whether a chunk is
  unfinished, then its unsent bytes.
- The pump of an undivided socket, which asks without a bound, ends because only
  its own task reads: pending work, then the unfinished chunk, then its bytes.

Wrong edits that ask without the bound, or that drop a completion, are refused.
The clients are written in the template; the script pins the loop conditions and
calls of production. They assume that every write or flush returns, which the
`send_timeout` gives (without one, a stream that takes nothing holds the call),
and fewer than 2^64 flushes in one call. The undivided flush in
`WebSocket::flush` counts the same chunks, but its turns without a completion,
where it reads ahead and waits, end only by those limits; that loop is not
proved. The `pings_` cases in
[liveness.rs](../crates/ritsu-ws/tests/liveness.rs) test both.

### The port and write cursor

[The port client](../crates/ritsu-ws/proofs/port.rs) drives the production
slot, cursor and notification steps over arbitrary contention, return,
load, short write and flush sequences. Exactly one of the slot and the two
holders has the original writer. At every cut `taken + remaining = loaded`;
return moves the entire cursor without changing either side. Successful
acquisitions equal returns plus currently held leases, so every completed
transfer balances exactly once, including repeated cancellation cuts. Only a drained,
flushed chunk is recycled. A failed count (zero or too large) cannot advance
the cursor. A stop may abandon the suffix; it does not retry it.

Return requests a release broadcast, then a residue broadcast if work is
still visible. The recheck matters: a new holder may already have taken the
port. This is a proof of requests under [the signal contract](tcb.md#websocket-transport),
not of Rust drop glue, the lock, listener registration or delivery. The
[controls](../scripts/ws-session-control.sh) also break release, recheck,
flush and offset handling. Ordering at load is a separate obligation.

### Accepted frames and replies

[The session client](../crates/ritsu-ws/proofs/ws_session.rs) runs the
[production transitions](../crates/ritsu-ws/src/outgoing.rs), including
`Encoder::encode`, on arbitrary histories. `receive` checks the input
premise of `apply` through `Decoder::buffered` and `Decoder::decode`. `history` starts with
empty frames and a flushed chunk. While output is live, scheduled data
followed by queued data equals all accepted encoded data. At every cut,
bytes taken by the stream followed by the exact unsent suffix equal the
concatenation of loaded batches. `Cancel` changes neither. A batch is
installed only at a flushed boundary. It contains, in order:

1. Each retained ping payload encoded as a pong, oldest first. While open,
   a seventeenth ping displaces only the oldest. There are at most 16 pops,
   2,000 live payload bytes and 2,096 encoded reply bytes per batch, including
   client masks. A previous batch can still be in flight. This bounds work
   per ping and per drain, not total work for infinite input, deque capacity,
   copying unrelated queued data or time until a peer reads.
2. At most one pending keepalive ping, then the entire accepted data queue.
   Controls can precede queued data, never a partial frame. `append` proves
   exact split points, opcode, FIN and masking for arbitrary fragment sizes,
   including the single frame for empty input. `needed` proves the key count
   by induction without relying on the unsupported `usize::div_ceil`.
3. The first close, if any. A peer-first close replies with the same code
   and empty reason or no status at all. The application retains the original.
   The encoder latch and admission invariant exclude a second close or data
   after it. New pings are ignored once closing starts. A stop may discard
   unscheduled frames. These are safety claims, not guaranteed delivery.

The proof assumes successful allocation, valid application close frames,
representable reservations and counters, the correct role and fresh client
keys on successful reservation (no keys on the server). The history supplies
stream completions and cancellation at synchronous boundaries. It does not
verify system randomness, generated futures or the mutex adapters.

### Refusal at the decoder boundary

`Inbound::step` calls `Frames::reject` on decode failure. `receive` in the
session root checks that the same error is latched by the decoder and
selects `Failed` from a fresh shutdown. `orders` also checks that transition
from an open read side with arbitrary prior output stops or local close.
`history` includes refusals between arbitrary writes, cancellations and
controls. The first refusal while output is live and not closing schedules
only a status: 1009 for frame or message size, 1007 for invalid UTF-8,
1002 otherwise. It preserves the queue, including earlier pong obligations.
An existing close is never replaced; stopped output cannot promise delivery.
Timeout and transport outcomes are local results, not decoder refusals.
After a local close, incoming messages can still be delivered until the
peer closes; `close` drains them. After peer close the decoder discards input.

### Shutdown and peer waits

[The service clients](../crates/ritsu-ws/proofs/support/ws_wait.rs) use
[shutdown](../crates/ritsu-ws/src/shutdown.rs) and
[waits](../crates/ritsu-ws/src/waits.rs) directly. `orders` checks any
order of local close, peer close, failure, cancellation, drop and service.
The first stop sticks. A stopped writer alone does **not** end reads, and
dropping the sender alone leaves the receiver alive. Dropping the receiver
halts the writer. The decision and shutdown deadline survive cancellation;
the result is published only by the step after shutdown of the write side.
`settle` proves a decreasing rank once the close deadline has passed and
buffered input has drained: final probe, expiration, shutdown and report.
The peer-close and protocol-error branches need service of their final
flush, and the client may wait for server EOF under a retained deadline.
This is not unconditional termination if a future is never driven again.

`write_wait` preserves the first absolute deadline across cancellation and
interruption. First expiry allows the documented 10 ms chance, never a
second one. Only completion clears the slot. `first_flush` uses the successful
`retry_write` transition to check that an undivided sender's commit of a flush done at the first poll
clears the stall wait when enabled and records the same delivery and close
state without changing output bytes, and that a flush not done changes nothing. The caller retains the checkpoint and
falls back for closing, outstanding read-ahead turns and
unfinished input; the poll and the caller wiring
are trusted. `quiet` proves that a ping
uses the later of the last receive and last ping, does not move the idle
limit, and that the message deadline stays at its start plus the limit
whatever the turns did. For an unfinished message outside closing, the blocked
send's `ahead_expired` agrees with the receive deadline at every such cut.
A poll after a limit is judged by `look`: pending counts as silence only if
the poll did not wake its own task. Otherwise the call was interrupted or gave
way, and `settle` repeats it. `silence` lets the environment interrupt any
number of polls in a row and proves that the wait ends only on a quiet poll or
after 256 repeats. Controls call an unknown answer quiet or drop the repeats.
That a stream wakes its own task whenever it is pending without having looked
is an assumption about the stream; those of Ritsu do. The waker, the timer and
their order in `attempt` are tested, not proved.

Idle wins ties. An output retry can bring the next wake
forward but cannot delay it. Closing preempts keepalive. Disabled limits
and clock overflow (`checked_add` returns `None`) do not imply finite waits.

`Closing::start` and `server` arm separate slots for the close handshake
and client EOF. Each preserves the other's slot and never renews a stored
instant. `Phase::Ending` carries the shutdown deadline with its decision,
so resuming a cancelled shutdown takes both from one observation. In the
undivided reader `receive_expired` rejects an earlier output retry even if
service is late enough that the receive deadline has now passed. Equal
instants count for receive. These checks cover the production decisions,
not timer registration. The undivided no-repeat guarantee also depends on
committing a ready chunk before the enclosing timeout retires its timer.
`write_order` exercises that order with a virtual clock and an observer
whose destructor panics. It is not a proof about arbitrary unwinding.

`Outcome::report` and `usable` return the [public enum](../crates/ritsu-ws/src/public_error.rs).
The `distinguish` client proves equality of reports **iff** the inputs are
identical, separately for all seven receive variants and the four writer
stops plus no stop. Normal receive closure is `Ok(None)`, never EOF. The
protocol payload and I/O kind survive; the original I/O object was already
reduced to its kind before storage. This is not a claim about the later
conversion of public errors into `io::Error`, where multiple timeouts
intentionally have the same kind. Controls conflate idle and message expiry,
replace I/O with EOF, or treat a stalled writer as closed.

**Open:** [clock and transport assumptions](tcb.md#websocket-transport)
are not a refinement proof for the generated futures. In particular, the
clients do not prove that every `Link::wait`, blocked-send read-ahead
slice, handshake, finish or shutdown poll registers its selected timer,
that every `Changed` is eventually followed by a serviced cut, or that
cancellation runs both destructors. The smallest failing scope-exit check
on the pinned verifier is below. The destructor verifies; `cancel` fails
its postcondition. The same missing link applies to `Stopwatch` charging
and lease return. A separate `async fn service() { core::future::pending::<()>().await; }`
needs specifications for `Pending` and `pending`; verifying selection alone
would still not prove registration, drop or repoll. In `time/limit.rs`,
`Limited::poll` projects the operation and passes the running timer to
`poll_race`. Even isolating just its timer poll fails the following
postcondition (`armed` is an uninterpreted deadline observation). Future
laws alone do not say which deadline survives Pending. Linking each phase,
including opening handshake and read-ahead, to its actual registration
needs a timer poll and cancellation contract. No production body is admitted.

```rust,ignore
fn wait<F: Future<Output=()> + Unpin>(timer: &mut F, cx: &mut Context<'_>, deadline: u128)
    -> (p: Poll<()>)
    requires old(timer).obeys_future_laws(), armed(*old(timer)) == Some(deadline),
    ensures p is Pending ==> armed(*final(timer)) == Some(deadline),
{ Pin::new(timer).poll(cx) }
```

```rust,ignore
struct Lease<'a>(&'a mut bool);
impl Drop for Lease<'_> {
    fn drop(&mut self) opens_invariants none no_unwind { *self.0 = true; }
}
fn cancel(b: &mut bool) ensures *final(b) { let _l = Lease(b); }
```

## Decoder invariant and scope

[The codec root](../crates/ritsu-ws/proofs/codec.rs) loads [frame.rs](../crates/ritsu-ws/src/frame.rs), the message types, mask, UTF-8 and admission code by path. The production `advance` loop starts each iteration with room for another header byte or a payload with bytes remaining. A successful header consumes at least one byte. A payload completed in that same iteration needs no extra trigger, even at length zero. A nonfinal frame may loop without delivering an event; the remaining input strictly decreases. Every returned event consumes a positive prefix, the suffix is unchanged, and a successful call without an event consumes all input. A returned data message also leaves the decoder between messages: no partial message, active frame or header prefix. `Inbound::step` uses this result to reset the completed message's wait charge and return it without touching control state.

The size field charges announced bytes, not allocated bytes. While data is in flight,

```
size = binary bytes or (encoded text bytes + pending UTF-8 bytes)
       + frame.length - frame.received
```

The second term is zero between fragments and during a control frame. The live charge never exceeds the message limit, and each data frame fits the frame limit. A control has a separate buffer of at most 125 bytes. After delivery `partial` is empty; `size` may still describe the previous message and is replaced, not accumulated, on a new data header. For example `82 03` charges three and holds zero. Neither capacity nor memory after failure is characterized by that equation. Errors latch: later calls return that same error. After a peer close, calls discard all input and deliver nothing. The sender rejects all later attempts without changing output. This says nothing about previously queued writes or a required close reply in `session.rs`.

`Decoder::gathered` proves its result equals the retained payload in this
invariant. On a successful session decode step, the change in retained or
returned payload separates data bytes from headers and controls. An offer
covers at most 16 KiB even for a larger read or handshake suffix. Before
another step, either receive path yields if non-data work reached 16 KiB;
the last step can cross that threshold by less than 16 KiB. The tests check
yielding during both ordinary receives and blocked sends, and accounting on
a buffered 64 KiB message. The generated futures, their scheduler effects
and elapsed poll time are not proved by the decoder invariant. The
[session links](#session-links) check the step, the checkpoint and the wake of
`yield_now`.

[The trace client](../crates/ritsu-ws/proofs/support/trace.rs) repeatedly calls production `decode` and bounds event count by bytes consumed, with close last. It compares total consumption when both runs succeed. Summing successful counts on failed runs is **not** split invariant: as a client, `81 01 ff` fails with `InvalidUtf8` without a count, but the first two bytes alone return `Ok((2, None))` before the same failure. See `an_error_has_no_consumption_count`. Do not treat `Err` as a zero-byte step.

[Header collection](../crates/ritsu-ws/proofs/support/ws_header.rs) records the first decision other than pending. `prefixes` proves every earlier nonempty prefix was pending. `split_header` calls `read_header` on both partitions and compares the live header, charge, stopping byte and exact result, even on malformed input. The byte count on error is private to the header proof. `short_masked` is also the admission for a buffered final binary frame that can be finished without constructing resumable state. The `short_binary` client composes the same header-prefix decision and payload fold, proving the same event, charge, and first delivery position; an incomplete offer or a frame that does not qualify stays on the streaming path.

[The byte fold](../crates/ritsu-ws/proofs/support/ws_stream.rs) projects the live prefix, frame, charge, partial message (including pending text), control bytes, limits, side and close state. It ignores allocation identity and unused scratch. `read` advances this fold to header admission; `payload` proves bulk consumption agrees with repeated bytes at the current key offset. An impossible text prefix stays impossible. `settle` finishes on the last byte, including an empty frame's last header byte. A failure absorbs the suffix; close discards it. Production `decode` proves the fold on its successful prefix or the first error on the offer, not merely a relation between two model executions.

`two_calls` compares one `decode` with a call up to a cut and, only if still pending, another on the remainder. A delivery has no event on the prefix one byte shorter. Since later input cannot retract an event, both runs stop at the same successful count and return the same event and live state, or report the same error. `drain` carries the untouched suffix and ordered event projection across calls. `split_total` compares one drain with two. `pieces` inducts over arbitrary lists, including empty pieces, and `any_split` compares two lists with equal concatenations from fresh decoders with equal roles and limits. Events distinguish text, binary, ping, pong and close, including the optional status and reason bytes. The runs have equal first errors or equal live successor states. The claim is about the frame codec, not scheduling, I/O or session callbacks.

## Wire and text

`round_trip` runs the actual encoder into an empty vector, then the opposite decoder on the result. It requires a fresh codec pair, one final text or binary message within both peer limits, valid UTF-8 for text, the correct key presence, a 63-bit length and room for the 14-byte reservation in `usize`. The output contract also covers an existing prefix and unchanged output on rejection. `recover` identifies the 7-, 16- or 64-bit length, FIN, opcode and key. `same_network` connects the input to the incremental header buffer. `message_input` implies one delivery of exactly the original message bytes and consumption of the entire frame. This does not validate arbitrary raw text passed to `encode` or establish key unpredictability.

[The fragmented client](../crates/ritsu-ws/proofs/support/ws_fragments.rs) runs `encode` and drains the opposite production decoder for each frame in an arbitrary legal list. The expected events come from the original unmasked fragments. A continuation appends to the previous bytes, while ping and pong deliver their own bytes and leave the message open. Text prefixes must be repairable and complete at FIN; a nonfinal fragment can end inside a scalar. The same length, reservation, side and data-limit premises apply per frame and cumulative message. A legal list may end with a pending message. Close terminates rather than interrupts a message, and is covered by the split theorem, not this round trip.

[The mask client](../crates/ritsu-ws/proofs/websocket.rs) checks two in-place applications and append after in-place masking. The specification indexes the four-byte key with mathematical `(offset + i) % 4`; the code reduces the offset before adding. It assumes no slice alignment. Explicit 16-byte blocks replace unsupported chunk, array and iterator adapters. A simple indexed byte loop gave scalar XOR only. In the stable arm64 release object, `objdump -d --demangle` shows `eor.16b` in both production loops before and after, not a timing or cost-equivalence result. The first verified append loop still had a capacity check per block. The [two-pass trial](http-framing.md#mask-and-chunk-follow-up-obligations) missed the CPU gate. The current proof uses the [trusted whole-block iterator](tcb.md#websocket-mask-append) for the complete 16-byte blocks. The caller proves that the append keeps the order and the mask phase. The proof also establishes that the initialized prefix of the stack buffer equals the masked remainder before appending that slice once. `xor_word` proves all four packed byte lanes using bit-vector arithmetic, and the remainder loops prove the accumulated tail and final zero to three bytes at the same mask phase. No additional trusted conversion is needed. Codec and session proofs that use masked append inherit the iterator assumption.

[The text client](../crates/ritsu-ws/proofs/text.rs) checks an arbitrary split. `push` preserves the ordered concatenation of text and pending bytes on every successful call. The pending part has at most three bytes, can be completed, and has no nonempty complete prefix. An error means no suffix can repair the input. Cancellation of a valid prefix follows from vstd, not a decoder axiom. `finish` rejects a pending scalar at data FIN, including continuation FIN. Close payloads require zero bytes or a legal code followed by complete UTF-8. The [trusted std contracts](tcb.md#standard-collections-and-guards) and their differential test cover checked conversion and its two error accessors. No production logic is assumed. Allocation success, Rust, Verus, vstd, transport, clocks and caller behavior remain outside the proof.

## Reproduction

```
python3 scripts/run-proofs.py --fresh crates/ritsu-ws/proofs/{websocket,text,codec,port,ws_session}.rs
bash scripts/websocket-control.sh
bash scripts/ws-session-control.sh
cargo +stable test --locked -p ritsu-ws --features http --lib --test frame --test properties --test connection --test liveness --test corpus --test size
cargo +stable test --locked --release -p verus-memory --test checked_utf8
cargo +stable rustc --locked -p ritsu-ws --release --lib -- --emit=obj=target/ws.o
objdump -d --demangle target/ws.o
bash scripts/check.sh affected
```

The library proof glob runs the roots. `scripts/websocket-control.sh` mutates production decisions, not contracts, and requires verification diagnostics. It covers ordered errors, admission, charge, progress, key phase, control and fragment retention, terminal calls, length serialization and message delivery. The codec and header clients also pass with `--smt-option smt.random_seed=1`, `3` and `7`.
