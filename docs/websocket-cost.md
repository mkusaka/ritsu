# WebSocket echo cost

Count executed instructions to locate work, not to decide whether to ship a
cut. Protect byte-exact text and binary delivery, mask/UTF-8 checks, header and
message limits, queue bounds, cancellation, fairness, and every deadline.
Keep both protocol proof suites; do not trade idle, incomplete-message or
close deadlines for a benchmark win.

## Criteria before running

Use the server-only `perf/echo-cost` Callgrind harness with the validating peer
outside the tracer, default limits, and official stable Rust. Use a reused,
post-upgrade loopback connection with TCP_NODELAY. Compare text and binary at
4, 64, 4,096 and 65,536 payload bytes, in one or four masked input frames, with
one unmasked reply. Use identical traffic and toolchain for each code cut.
Rank exclusive emitted functions by the larger of two consecutive sample
intervals; report both slopes and flag changes over 5% relative to the second.
Inlining can move cost to the caller. For unstable per-function counts, report
that rather than assigning a fixed cost. An empty GET/200 on a reused HTTP/1.1
connection is a follow-up ranking only.

Candidate hypotheses: eager timeout state construction can account for
fixed cost even when the operation never waits; the short binary mask/append
can avoid the full-block path when there is no full block. Compare these with
no change. A missing saving rejects that hypothesis in that cell. Keep time
spent suspended, actual timer registrations and framing checks distinct from
the instructions used to prepare those paths.

Adoption is separate, by the [rules of the screen](#deciding-screen-on-free-linux-runners):
free Actions hosts on x64 and ARM64, rotated rounds, same-host pairs, and two builds of
each commit. Record verified messages/s, server CPU/message and
end-to-end p99 under throughput and fixed comparable load. Do not adopt with
more than 3% CPU/message or throughput regression or more than 5% p99
regression on either architecture, and require a reproducible benefit over
present in at least one metric. Missing samples, incorrect
replies or a client-limited throughput case gives no verdict. Tungstenite is a
reference, not a substitute for the present-version control.

## What the reference does differently

Comparison: [Tungstenite 0.30.0](https://docs.rs/crate/tungstenite/0.30.0/source/src/protocol/)
(`frame/mod.rs`, `frame/frame.rs`, `mod.rs`, `message.rs`) and
[Tokio-Tungstenite 0.30.0](https://docs.rs/crate/tokio-tungstenite/0.30.0/source/src/lib.rs)
(`Stream` and `Sink` implementations). Neither arm performs the upgrade or TLS
in the measured window. Both require client masking, check opcodes and RSV,
validate text and inspect continuation and control sequencing.

| Work | Ritsu defaults and contract | Tungstenite defaults and path |
| --- | --- | --- |
| Frame admission | `rules::read_header` rejects invalid direction, non-minimal lengths, illegal control headers, and oversize announcements before taking payload. Limits are 16 MiB per frame and per message. | `FrameCodec::read_frame` checks the 16 MiB frame limit before reserving, then reserves the announced payload; it parses extended lengths without Ritsu's shortest-encoding check. `read_message_frame` checks RSV, control and fragment rules on the complete frame. The message limit is 64 MiB; unfragmented messages are checked after frame read, fragments before adding to the message. |
| Read storage and validation | `Input::read` starts with a 16 KiB request; the socket's append operation can wait without a fresh allocation. The [later upload pilot](upload-reads.md) tests larger offers only inside an admitted data frame after a full ordinary read. `Decoder` grows owned `Vec`/`String` with actual bytes, fuses binary copy/unmask, and validates text as bytes arrive, retaining an incomplete UTF-8 character. | `FrameCodec::read_in` resizes/initializes its `BytesMut` before reading (128 KiB default buffer); `split_to`/`freeze` can share backing storage for a single frame. It masks in place once the frame is complete, then validates text; fragmented messages have an accumulator and incremental text validation across frames. |
| Reply | `Outbound::queue` accepts atomically, encodes to a reusable buffer, and the chunk cursor commits partial writes and flush. Ordinary echo uses scalar writes, not writev. Bounded read-ahead lets a blocked send make receive progress; the normal `send` path checks the 64 KiB write high-water mark before admitting another message. | An owned `Bytes`/`Utf8Bytes` message can be sent back without first copying it to a new message. `FrameCodec::buffer_frame` still formats/copies payload into the output buffer and `write_out_buffer` records short writes. Default maximum write buffer size is unlimited; `Sink::send` flushes each reply in this comparison. |
| Timers and fairness | Chunk progress, alternating send/read-ahead, idle/ping, unfinished message, close and client EOF all have separate rules. Cooperative checkpoints and an operation-first timeout keep a poll fair without treating a ready peer as silence. | The library drives protocol and close transitions and queues automatic control replies. No corresponding automatic idle/ping, partial-message, write-stall, or close deadlines in these default stream/sink paths. Tokio transport still has its own cooperative scheduling. |
| Dropping a pending future | Input, accepted output, write cursor and time limits live on the connection. `accepted()` distinguishes an accepted `send` from one that never queued; on a cancel-safe stream, resuming cannot replay committed bytes. | `poll_next` and the codec keep buffered receive state, and the sink retains written/buffered output across `WouldBlock`. A dropped `SinkExt::send` may have handed ownership to `start_send` already; it has no equivalent acceptance counter or retained library deadline to reconnect that call to its retry. |

The wait guards are real work even on a fast stream, but the initial profiles
count many `Limit::timer` calls on ready operations, **not** one OS timer
registration for each of them. `TcpStream` flush has no queued TCP data to
push; the generic WebSocket path must still call flush for buffered and TLS
transports. Do not delete the flush or readiness checkpoints to make TCP win.

## Server-only attribution

On Linux arm64, Rust 1.101.0 and Callgrind 3.24.0, the present core at
`cc8e1b98` used **3,356 Ir/message** for a four-byte binary frame, versus
**1,775** with Tokio/Tungstenite (+1,581). The 4/64-byte one-frame gap is
mostly fixed WebSocket and deadline/flush work, not a per-byte mask loop.
At 64 KiB, bulk mask, copies, and UTF-8 dominate; Tokio also pays for UTF-8
and memory initialization. Four input frames raise codec work on both arms;
that reduces the gap in several cells, despite increasing absolute cost.

With a disjoint tally on the late four-byte binary slope: WebSocket and
UTF-8/its iterator bodies account for 1,871 versus 736 Ir (+1,135), runtime
I/O/operation wrappers for 212 versus 141 (+71), and named libc allocator and
bulk-memory bodies for 190 versus 51 (+139). The remaining +236 is net across
other emitted functions, including the timeout wrapper and clock, harness
and runtime scheduling, not one residual operation. The largest additional
small-frame bodies are `Decoder::decode` (510), `WebSocket::flush` poll (271),
`Whole::step` poll (254) and `Limit::timer` (204). `Limited<Whole::step>::poll`
adds 148; `Timer::drop` adds 56 and `Instant::now` 94. `Decoder::decode`
includes header admission and frame transitions, not just unmasking. The
standalone output encoder is 88, whereas Tungstenite's `Frame::format_into_buf`
is 82. Neither comparison assigns glibc's complete `memcpy` body to one caller.

The lane reuses `perf/echo-cost.py`, `perf/cost-map.py` and `cost-work` from
`perf/echo-cost` at `41591ce1` for measurement only. Allow both echo message
types, generate either one frame or four equal pieces, verify the complete
wire reply, and count only the server (no peer or park detector). In every
run warm one exchange and use 128/256/512 counted replies; write trains of
up to 1,024 messages or 256 KiB payload, whichever is smaller. Compare
`(Ir256−Ir128)/128` and `(Ir512−Ir256)/256`. The profile uses non-PIE release
executables with unwind tables and the same default configurations and
harness overlay for all three Ritsu revisions. Use the two slopes below for
the noise check. On function ranks, `*` means its own slopes differ by more
than 5%; it can appear in a cell with stable total. Ranks are exclusive emitted
functions, not inclusive stacks (LLVM may inline one named function into another).

| Bytes / type / input frames | Ritsu early → late | Tokio/Tungstenite early → late | Ritsu minus reference (late) |
| --- | ---: | ---: | ---: |
| 4/binary/1 | 3,369 → 3,356 | 1,851 → 1,775 | +1,581 |
| 4/binary/4 | 5,021 → 5,013 | 3,991 → 4,003 | +1,010 |
| 4/text/1 | 3,335 → 3,394 | 1,776 → 1,848 | +1,547 |
| 4/text/4 | 5,007 → 5,082 | 4,338 → 4,345 | +738 |
| 64/binary/1 | 3,348 → 3,346 | 1,794 → 1,774 | +1,572 |
| 64/binary/4 | 5,723 → 5,680 | 5,225 → 4,410* | +1,271 |
| 64/text/1 | 3,496 → 3,497 | 1,959 → 1,951 | +1,546 |
| 64/text/4 | 6,125 → 6,116 | 5,045 → 5,336* | +779 |
| 4096/binary/1 | 7,463 → 7,514 | 4,110 → 4,155 | +3,359 |
| 4096/binary/4 | 9,639 → 10,757* | 7,268 → 7,528 | +3,229 |
| 4096/text/1 | 10,108 → 10,021 | 6,236 → 6,243 | +3,778 |
| 4096/text/4 | 12,872 → 12,573 | 9,590 → 9,963 | +2,609 |
| 65536/binary/1 | 67,607 → 66,729 | 41,868 → 41,877 | +24,852 |
| 65536/binary/4 | 68,940 → 69,489 | 53,416 → 53,403 | +16,087 |
| 65536/text/1 | 107,237 → 108,973 | 74,717 → 74,594 | +34,379 |
| 65536/text/4 | 108,317 → 111,228 | 86,518 → 86,523 | +24,706 |

[Function rankings by cell](websocket-cost-ranks.md) list the top emitted
bodies of the two codecs, I/O and allocator/bulk memory. The matrix uses
ASCII text; invalid UTF-8 and splits inside non-ASCII characters are covered
by the codec and session tests, not represented by these costs.

## HTTP/1.1: where to look next

The earlier **11,579 versus 9,666** Ir came from the combined server/peer
`cost-map` operation with one outstanding GET. The follow-up here isolates the
server and sends trains of 32 reused-connection GETs with `Host`, checking one
200 and empty body per request. Rank from the same three samples as WebSocket;
Ritsu's server-only slope is 8,034 → 8,041, Hyper/Tokio's 3,986 → 3,946.
Those are different boundaries and pipeline depth, not an explanation of a
one-for-one 1,913-Ir difference.

| Rank | Ritsu self Ir/reply | Hyper/Tokio self Ir/reply |
| ---: | --- | --- |
| 1 | libc `memcpy` 492 | `Server::parse` 405 |
| 2 | `cost_work::native` poll (includes inlined server code) 481 | `Server::encode` 304 |
| 3 | `framing::head_line` 468 | libc `free` 288 |
| 4 | `RequestParser::parse` 436 | `http1::Connection::poll` 216 |
| 5 | `collect::commit_field` 295 | `httparse::parse_headers_iter_uninit` 213 |
| 6 | libc `free` 282 | `Buffered::poll_flush` 191 |
| 7 | `Limit::timer` 238 | libc `malloc` 165 |
| 8 | `Instant::now` 233 | `httparse::Request::parse_with_config_and_uninit_headers` 147 |
| 9 | `parse::request_line` 223 | `Dispatcher::poll_write` 135 |
| 10 | `parse::valid_host` 214 | `Dispatch::recv_msg` 106 |

Three follow-up lanes, in order: **(1)** head scanning and request/field
validation (`head_line`, `RequestParser::parse`, `request_line`, `valid_host`),
looking for repeat passes without bypassing validation; **(2)** stored fields
and response ownership (`commit_field`, allocator and `memcpy`), tracing callers
before deciding what to reuse; **(3)** small-reply transport and timeout setup
(`Transport::send`, `write_once`, `Limited`, vectored write), comparing ready
and genuinely blocked I/O before changing any deadline. Check these under
unforced streaming and one outstanding request. No HTTP optimization is
claimed from this ranking.

## Cut 1: skip the whole-block append when there are no whole blocks

| Four-byte binary message | Changed bodies, before → after (late Ir/message) | Total before (early → late) | Total after (early → late) |
| --- | ---: | ---: | ---: |
| One frame | `extend_masked` 101 → 83; `Vec::extend_trusted` 52 → 0 | 3,369 → 3,356 | 3,264 → 3,270 |
| Four frames | `extend_masked` 269 → 203; `Vec::extend_trusted` 208 → 0 | 5,021 → 5,013 | 4,798 → 4,702 |

The tail append already grows the vector when needed. Skip the empty iterator
and the separate reserve in this case; for at least one whole block, keep the
same reservation, fused iterator and verified tail. The split limits and XOR
postcondition are unchanged, including empty, rotated-key and continuation
inputs. No new trusted body, no different header/body check, and no change to
write acceptance, cancellation, control or deadlines. At 64 bytes in one
frame the changed wrapper costs 45 → 47 Ir and its iterator remains 88; the
whole-server totals move in opposite directions across the two slopes. This
is a short-block cut, not a steady gain for long frames.

## Cut 2: a ready absolute timeout does not need a timer

| Message | Total after mask cut (early → late) | Total with lazy timer (early → late) |
| --- | ---: | ---: |
| 4-byte binary, one frame | 3,264 → 3,270 | 2,982 → 3,034 |
| 4-byte binary, four frames | 4,798 → 4,702 | 4,449 → 4,489 |
| 4-byte text, one frame | 3,399 → 3,335 | 3,088 → 3,101 |
| 64-byte text, four frames | 6,038 → 6,096 | 5,753 → 5,841 |

For four-byte binary, one frame, `Limit::timer` is **204 → <1** and
`Timer::drop` **56 → <1** (late Ir/message, rounded); the sum of `Limited`
poll bodies is **212 → 202**. A ready system operation no longer constructs
and destroys its timer state. When it is pending and the absolute deadline
is finite, the timer still uses that deadline and the same registration path.
A never-deadline needs no timer under the system clock. Relative first-poll
start and test-clock capture still happen before polling the operation.
The operation still wins a tie, withdrawal still drops an enrolled timer,
and a spent cooperative budget gets its same extra turn on expiry. The
`resolve` proof and the source check still enforce operation-first resolution.
This cut does not remove the clock samples or deadlines in the WebSocket
session, or change flush, fairness or partial-write accounting.

The WebSocket interrupted-poll repair (`fa7d8d25`) changes the post-expiry
session probe, not `Limited` or the mask append. Keep its bounded retry and
close-timeout tests; skipping creation of an unpolled timer is not a license
to skip a final readiness attempt.

## Whole-server counts across both cuts

| Cell | Baseline early → late | After mask cut | After timer cut | Combined Δ (late) |
| --- | ---: | ---: | ---: | ---: |
| 4/binary/1 | 3,369 → 3,356 | 3,264 → 3,270 | 2,982 → 3,034 | −322 |
| 4/binary/4 | 5,021 → 5,013 | 4,798 → 4,702 | 4,449 → 4,489 | −523 |
| 4/text/1 | 3,335 → 3,394 | 3,399 → 3,335 | 3,088 → 3,101 | −294 |
| 4/text/4 | 5,007 → 5,082 | 5,023 → 5,043 | 4,864 → 4,775 | −307 |
| 64/binary/1 | 3,348 → 3,346 | 3,402 → 3,282 | 3,155 → 2,994* | −353 |
| 64/binary/4 | 5,723 → 5,680 | 5,701 → 5,694 | 5,458 → 5,389 | −291 |
| 64/text/1 | 3,496 → 3,497 | 3,442 → 3,461 | 3,233 → 3,151 | −345 |
| 64/text/4 | 6,125 → 6,116 | 6,038 → 6,096 | 5,753 → 5,841 | −275 |
| 4096/binary/1 | 7,463 → 7,514 | 7,460 → 7,328 | 7,196 → 7,267 | −247 |
| 4096/binary/4 | 9,639 → 10,757* | 10,031 → 9,833 | 10,469 → 10,698 | −59 |
| 4096/text/1 | 10,108 → 10,021 | 9,979 → 10,125 | 9,700 → 9,759 | −262 |
| 4096/text/4 | 12,872 → 12,573 | 12,801 → 12,767 | 11,901 → 12,553* | −20 |
| 65536/binary/1 | 67,607 → 66,729 | 66,887 → 67,212 | 66,850 → 66,717 | −12 |
| 65536/binary/4 | 68,940 → 69,489 | 69,167 → 69,030 | 68,190 → 69,127 | −362 |
| 65536/text/1 | 107,237 → 108,973 | 108,732 → 108,547 | 107,925 → 107,536 | −1,437 |
| 65536/text/4 | 108,317 → 111,228 | 113,958 → 110,475 | 104,940 → 104,736 | −6,492 |

The four-byte one-frame bundle saves 322 Ir on the late slope (**9.6%**).
The larger cells can change call frequencies in the socket transport and
allocator; these independent process traces do not isolate the largest
late-slope changes to either cut or predict a speedup. In particular the
four-frame 4 KiB binary early slope rises 830 Ir/reply even though the late
slope falls 59. Treat that cell as unresolved.

## Cut 3: admit an already-buffered short data header once

`rules::read_header` originally classifies the prefix after every new byte.
For a complete, masked, final 7-bit text or binary header at an idle frame
boundary, the first byte fixes the opcode and FIN, and the second fixes the
length and mask direction. None of the four key bytes can change admission.
Admit the header in one step only if it passes both size limits; otherwise
use the original byte path, which can reject at the first or second byte
without waiting for the key. Copy exactly the header, charge its full
announced length, and keep the same resumable frame. The payload, mask,
UTF-8, input cursor, deadlines, checkpoints and close path are unchanged.
No fields or heap allocations are added. The executable proof uses
`short_data` to show the same prefix decision and count; it still verifies
partition independence on the production decoder.

Prediction before a count: 100–250 Ir saved on a complete four-byte final
masked frame (baseline `Decoder::decode` was 510 Ir total). For extended
lengths, continuations, controls, unmasked frames and split headers there is
no predicted saving; the additional guard may cost instructions. Refute the
prediction with matched late slopes, not with only the count of an inlined
symbol. Compare one outstanding echo with trains of small messages and
1 KiB and 64 KiB payloads. For trains, verify that receiving syscalls per
message fall relative to one outstanding echo; a peer write is not proof of
a single server read. The 1.20× target at the old reference of 1,775 Ir is
2,130 Ir (904 fewer than 3,034). Recompute from the matched Tokio arm. The
instruction target and the CPU/p99 adoption screen are independent.

## Cut 4: do not repeat admission without a state change

The undivided `send` previously called `ready` then `queue`, both of which
checked stopped output, closing and acceptance-counter exhaustion. If the
first check finds room, no operation or suspension intervenes before append;
use its result once. If a flush for room is needed, use the checked queue
path afterwards. Read-ahead may have accepted the peer's close in that
flush. A new regression drains one previously queued message and the close
reply while requiring the waiting send to reject its new message. Split
senders and public `ready`, `queue` and `flush` keep their existing checks.
The verified append, chunk installation and partial-write cursor do not
change. Source reasoning and the regression cover the two new call paths;
the generated `send` future is not itself verified.

Predicted saving: 20–60 Ir per ready send, zero while flushing for room. Count
on the same workload; noise or a matching/regressing late slope refutes a
whole-exchange gain. This does not remove the flush poll. The TCP flush in
the benchmark is a no-op, but a TLS or buffered byte stream can suspend,
return an error, or hold the final close frame there. Treating those bytes
as delivered would be wrong. A socket-specific public capability or batching
replies that the application did not queue together is outside this cut.

## Cut 5: deliver decoded data without control dispatch

`Inbound::step` formerly checked whether the decoder was between messages
and passed a data event through `Outbound` and `Frames::apply` before handing
it to the caller. Every completed data event already leaves the decoder at
a message boundary. The executable contracts on `finish`, `payload`,
`advance`, `decode` and `buffered` now establish that fact. `Frames::apply`
also proves that a data event does not change outbound or peer-close state.
Reset the completed message's wait charge and return the data directly;
dispatch only controls to output. Bytes are still consumed before delivery. A ping inside a split
UTF-8 scalar leaves the old charge intact and schedules a pong; finishing
the scalar and delivering its message resets the charge without consuming
the next message in the already buffered input. The synchronous change adds
no fields, waits, payload allocation, or new trust.

Prediction: 20–60 fewer Ir per data delivery; no gain if the compiler already
removed the duplicate state inspection and pass-through. Refute with matched
late slopes and inspect the receive caller too, since these calls may inline.
The existing timeout, cancellation, close and slow-peer paths are unchanged.

## Cut 6: group the fused mask copy in four lanes

**Taken out.** The counts and the screen refuted the prediction below. On arm64 the
append body rose from 24,887 to 26,642 Ir per 64 KiB message, the whole server from
64,543 to 65,269, and `binary-65536-fragments` used 0.995 to 1.053 times the CPU of
the control on four of five hosts (1.257 on a noisy fifth). The shipped library is
compiled in several units, the probe below in one. In the shipped object the 64-byte
loop writes each masked chunk to the stack, compares addresses for overlap and copies
it from there to the vector, on both architectures. The 16-byte loop stays in a
register. It is back, with the instructions of the control. The four lanes remain in
the [in-place loop](#cut-9-reuse-the-wide-xor-lanes-for-in-place-text-masking), which
fell from 24,756 to 17,618 Ir on 64 KiB of text.

The late 64 KiB binary profile had 24,887 Ir in the fused append body.
Changing to a single 64-byte indexed XOR scalarized in an isolated stable
assembly trial on both Linux targets. Four explicit 16-byte operations
keep vector loads, XOR and stores, but need only one loop branch for all
four lanes on arm64. On x86_64 the old compiler already grouped two lanes.
This keeps a single copy pass, unlike the earlier two-pass trial. A verified
split sends complete 64-byte groups to the wide iterator, complete 16-byte
blocks to the existing narrow path, and leaves the 0–15 byte tail unchanged.
Neither iterator changes key phase, allocation/reservation, limits or byte
ownership. The same iterator contract covers both widths; it is not an
end-to-end memory-traffic proof.

In isolated `rustc +stable -O --target TARGET --edition=2021 --crate-type lib
--emit asm` builds, wrap the mask module in an exported function calling
`extend_masked`. Count instructions in the emitted looping lane sequence,
from the branch target through its back edge. Counts exclude setup, the
short remainder and code outside this module:

| Linux target | Old loop per 64 B | New loop per 64 B | Fewer Ir at 1 KiB / 64 KiB if the same loop dominates |
| --- | ---: | ---: | ---: |
| arm64 | 24 | 12 | 192 / 12,288 |
| x86_64 | 22 | 16 | 96 / 6,144 |

This is static code shape, not a count or a timing of the server. Refute the
estimate with the matched 1 KiB and 64 KiB binary cells, and reject adoption
if extra setup or a compiler change regresses the CPU/p99 gate. No four-byte
saving is predicted: complete-block code is skipped there. A test crosses
both width boundaries and the tail with an unaligned input, existing output
prefix and nonzero phase; the unchanged split and fragment tests cover
resuming the decoder and leaving unrelated frames alone.

## Cut 7: finish a buffered short binary frame directly

When the decoder is between messages, one complete final masked short binary
frame can be delivered without installing and clearing a resumable frame.
Use the same `short_masked` admission as the header path and require the
entire body in the current offer. The decoder allocates and unmasks the same
owned payload and charges the same length; it does not include any suffix in
the message or store the length before admission. Empty frames work too.
An unfinished message, closed decoder, text, incomplete input or invalid
header still goes through the streaming decoder. Its two error exits latch
the error before returning, as the public decoder did previously. No new
memory survives a suspension and no deadline or control behavior changes.

The executable codec proof connects the direct result to `stream::run` for
the exact prefix and proves nothing was delivered on the previous byte. A
regression compares single cuts and byte-at-a-time input for two binary
messages (one empty) followed by an invalid header, and refuses them if an earlier
fragment is still open. If a refused header is not remembered in the direct short path, no
test fails, because the kept header bytes repeat the error. Only the proof of `advance`
catches it.

In a `cargo +stable rustc --locked --release --target aarch64-unknown-linux-gnu
-p ritsu-ws --lib -- --emit=asm` build, the binary
route in `Decoder::decode` visits 72 static instructions versus 198 on the
old route, excluding the common callee for mask/append. The selection of
branches is for an idle server and a complete legal short binary frame. The
function's stack adjustment is 112 versus 304 bytes (not total call depth).
The fallback tail-branches to `advance` after dropping its own stack frame;
it still pays the additional dispatch. Both builds call `decode` from
`Inbound::step`. Predict about 126 fewer decoder instructions in that path,
not 126 fewer ticks or a CPU/p99 gain. Refute with the matched 4-byte binary
slopes and check the text, split-header and large workloads for degradation.

## Cut 8: poll the flush once before building the timed wait

The original four-byte profile attributed 271 Ir to `WebSocket::flush`,
254 to `Whole::step` and 148 to the outer `Limited<Whole::step>` poll,
across the whole send. For native sockets the flush is immediate success, so
its deadline, timer state and nested polls are built for nothing.

When an undivided send is at the final flush of a fully written chunk, has no
outstanding turn, is not closing and has no unfinished input, it keeps the
cooperative checkpoint and polls the ordinary `flush` of the stream once. If it
is done, the send commits the same delivery and close accounting in place and
retires the same stall wait. If it is pending or was interrupted, nothing
changes, and the timed wait repeats it with the full limit. Dropping the first
pending flush relies on the rule that every wait here already relies on: a pending
operation has no effect when dropped. An error ends the output as before. This
applies to every stream, so a TLS flush is always called and never assumed.

The executable proof compares the commit with the timed and untimed successful
flush and shows that a flush that is not done changes no state. The poll itself and
the caller are not verified. One test has a flush that is pending first: it is
repeated in the timed wait, survives a cancellation without a second frame, and
fails only after its limit. Another spends the last cooperative unit on the
write and drops before delivery.

**First form, taken out.** A hidden `AsyncWrite::FLUSH_IS_NOOP` let native sockets
skip the flush without a poll. A screen of that cut alone (run 52941560390) gave no
verdict: on both Intel 6975P-C hosts the client passed its 80% limit in the
`binary-4` and `text-64` cases. CPU without the cut, relative to the arm with it:

| Host | `binary-4` | `text-64` |
| --- | ---: | ---: |
| ARM, three hosts | 1.060, 1.121, 1.056 | 1.041, 1.060, 1.062 |
| x86_64, AMD EPYC 9V45 | 1.023 | 1.010 |

The gain on the AMD host is inside the 3% limit, so the cut could not pass on both
architectures, and a constant in a public trait needs more than that.

The early poll keeps the instructions. Local Callgrind counts in a Linux arm64
container (Valgrind 3.24.0, Stable 1.101.0, the traffic of `perf/ws_counts.py`),
early → late:

| Case | With the constant | Early poll | Tokio/Tungstenite |
| --- | ---: | ---: | ---: |
| 4-byte binary train | 2,040 → 1,963 | 1,991 → 2,068 | 1,823 → 1,808 |
| 4-byte text train | 2,205 → 2,253 | 2,315 → 2,303 | 1,880 → 1,903 |
| 1 KiB binary | 3,512 → 3,562 | 3,564 → 3,585 | 2,330 → 2,414 |
| 64 KiB binary | 62,883 → 62,920 | 62,961 → 62,928 | 42,124 → 41,867 |

The binary train is at 1.14× on the late slope, within the 1.20× target. The hosted
count of [52977570858](https://github.com/mkusaka/ritsu/actions/runs/52977570858) gave
2,092.6 against 1,829.5 (1.144), but the slope of Tokio drifted by 5.5%, over the limit of
5%, so it gives no verdict on the target. On the Actions host the same train cost 2,567
without any cut. CPU and p99 of the early poll
alone are not measured.

## Cut 9: reuse the wide XOR lanes for in-place text masking

The original 64 KiB text profile charged about 24,892 Ir to in-place masking
on Ritsu. Reuse the proved four-lane XOR when the current slice has 64 bytes;
keep 16-byte blocks and the byte tail for shorter offers. Like the previous
in-place path, the loop changes only the offered bytes at the same mask
phase. It does not move UTF-8 validation, copy or allocate, or inspect a new
read. The loop proof covers either width at each step. The alignment and
phase oracle now includes every length through two wide blocks and a tail.
For 32-bit and big-endian targets the mask loops were read, not run.

In an isolated Stable 1.101.0 Linux-target assembly probe wrapping
`apply_mask`, the middle of a large buffer visits 17 rather than 24 loop
instructions per 64 bytes on arm64, and 21 rather than 24 on x86_64. Using a
remaining-length check instead of a last-start comparison emitted extra
bounds checks and did not reduce the x86_64 body. The chosen shape predicts
roughly 7,168 fewer loop instructions on arm64 for 64 KiB, before setup,
short offers and any change in compiler inlining; it does not predict a
four-byte binary benefit. Measure text (including short offers) and the
paired p99 screen before adoption.

## Cut 10: enter the receive future for waiting only after buffered decode

A receive already runs a cooperative checkpoint before checking its inbox
and shutdown. Decode the buffered frames in that same loop; create the input
wait future only on `NeedInput`. The two `with_out` calls retain their order
and scope, including on split streams. Decoder steps still record the same
message boundary or first protocol error. All read, keepalive, close and
unfinished-message waits use the unchanged slow path. There is no new
suspension between buffered frames and no skipped checkpoint.

In a Stable 1.101.0 Linux arm64 assembly probe for `WebSocket<TcpStream>`,
the ready buffered-message path visits 53 → 29 instructions from the
open-phase branch through result packaging (excluding the `Inbound::step`
and drop callees and the common epilogue). LLVM already inlined the old
child poll, but kept its state setup and `Progress` demultiplexing. The
macOS fixed-layout probe is unchanged: echo 2,016 B, connection 880 B,
receive 944 B and send 848 B. Expect a small instruction reduction on
buffered echoes, not a change in syscall count. Check the one-outstanding
case separately because it normally needs another read. A regression tests
both buffered replies with a cancellation at the intervening checkpoint.

## Cut 11: poll the write chunk directly inside the receive pump

The receive pump can poll `Chunk::send` and call `Outbound::sent` before
its existing checkpoint, without a child `Whole::step` future. Both
operations still run inside the pump's outer wait. Separate stall, close,
and read-ahead limits and their retry behavior are unchanged. Split
streams are unchanged. A regression cancels a receive that pumped a write
and reached a pending transport flush; resuming flush observes exactly one
write, two flush attempts, and the original error.

A matching Stable 1.101.0 macOS layout probe gives echo 2,016 → 1,984 B
and receive 944 → 912 B. Connection stays 880 B and send stays 848 B.
Expect lower retained idle storage, not a material per-message saving in
an already-buffered train. Confirm on the Linux idle gate.

**Rejected:** do not move `Outbound::sent` from inside the undivided
`flush` wait to after its return. Dropping the outer timer may destroy a
previous poll's waker and unwind. With the inner stall timer disabled, a
virtual-clock probe leaves that waker registered on a pending write,
repolls with a different waker when the write succeeds, catches the
previous waker's destructor panic, then resumes flushing. The moved
commit wrote a second copy; the control and pump-only cut write once.
Keep `Whole::step` within the `flush` wait even if the ready case could
use less polling.

## Cut 12: reserve masking keys only on the client

Servers never mask outgoing frames. Put the role check before counting
fragments for the key reservation and before reserving control-frame keys.
The encoder and `Frames::append` still choose the same fragment boundaries.
For clients the same verified count and key reservation run before any
frame is accepted, and load still stops on a reservation error. There is
no new state or API. The one-byte-stream test already sends and echoes
empty, text and binary messages on both roles, with fragmentation both
on and off.

In a Stable 1.101.0 Linux arm64 assembly probe, the server branch from
`Outbound::queue_checked` entry to the first append instruction visits
34 → 13 instructions including the old reservation wrapper, which did a
fragment-count division before learning that it was on the server. The
same default-fragment-size branch on x86_64 visits 48 → 13 instructions.
This predicts a small fixed saving, not new server counts or a change in
wire bytes or allocation.

## Cut 13: inline the short binary dispatch into buffered receive

The complete short binary decoder already proves admission, payload,
first event and unread suffix. Inline its wrapper and short path, not the
streaming fallback. This lets the receive step package the message
without a separate decoder return. No parser checks or contracts change.

In Stable 1.101.0 Linux arm64 library assembly the eligible buffered
binary branch visits 112 → 94 instructions for decode and session
packaging (excluding the shared mask callee); x86_64 visits 130 → 103.
On arm64, inlining only `decode`
left a separate `short_binary` call and visited 110. With both hints the
stack live before the mask call is 192 B instead of 240 B across the two
old frames, but the fallback calls `advance` from a 192 B frame instead
of 128 B after the old wrapper tail-call. These are static path counts,
not server counts. Check text and fragmented workloads and remove the
hints if the fallback regresses in the paired screen.

## Cut 14: keep the flush commit in the chunk future

`Whole::step` now returns the chunk's write future directly. A synchronous
completion closure records the result before that future returns `Ready`,
so an enclosing timeout cannot retire an observer before the byte cursor
and first error are committed. The separate stall and outer waits still
arbitrate exactly as before, including interrupted writes and the late
retry. The split port and receive pump keep their synchronous commit at the
existing caller boundary. Applying the same closure to the receive pump
raised its retained macOS layout by 16 B, so that variant was dropped.

In the Stable 1.101.0 arm64 Linux-target `WebSocket<TcpStream>` assembly
probe, the first ready timed write visits 238 → 221 instructions across
outer and inner waits, chunk completion and drop glue (excluding shared
clock, stream poll, and output-accounting bodies). The inner timeout is
now out of line; these counts include it, rather than assuming disabled
work from a missing symbol. Fixed macOS layouts remain 1,984 B for echo,
880 B for the connection, 912 B for receive and 848 B for send. The
virtual-clock observer-panic test from cut 11 still writes the frame once
and is now retained as `write_order` under the `test-clock` test feature.
These checks are not a server instruction or Linux idle-memory pass.

## Cut 15: apply masking to four-byte tail groups as a word

For the short remainder of a masked append, each complete four-byte
key period is now one word XOR. Pack and unpack in a fixed byte order,
then handle the final zero to three bytes. This changes neither the
existing wide/narrow loops nor the single append of the stack slice.
The bit-vector proof establishes the four output lanes; the two loop
invariants link them to the original mask phase and exact output prefix.
No allocation, in-place masking, input admission or UTF-8 rule changes.

In an isolated Stable 1.101.0 Linux-target probe the four-byte tail
preparation, after dispatch and before appending, visits 41 → 12 static
instructions on arm64 and 39 → 15 on x86_64. The one-byte case visits
14 → 16 and 14 → 18. This is not a measured echo saving. Check the fixed
four-byte train and also fragmented and short-tail traffic before adopting.

## Deciding screen on free Linux runners

Both arms hold the same interrupted-poll fix and `perf/connmem/Cargo.lock`.
The exact main commit merged into the test branch is the control. The historical
pair `72463da7` / `037f0dba` missed and will not be dispatched again. See the
[fragment follow-up](#fragment-tail-miss-and-next-pilot) for the next run order.

For historical instruction attribution, the stage list before the merge had
`2ee07358` as the candidate; those stages predate the interrupted-poll fix and
use an older lockfile. They cannot decide the screen:

```sh
gh workflow run websocket-cost.yml --ref perf/websocket-shape \
  -f candidate="$(git rev-parse 2ee07358)" -f present="$(git rev-parse cc8e1b98)" \
  -f before="$(git rev-parse 27336747) $(git rev-parse 9e300aaa) $(git rev-parse ed158ecb) $(git rev-parse aa6c4f99) $(git rev-parse 53abc069) $(git rev-parse f905eebe) $(git rev-parse 88d73161) $(git rev-parse 6a300ca5) $(git rev-parse 0cdcbe69) $(git rev-parse 9fd74c2c) $(git rev-parse 6ef55abb) $(git rev-parse 04086f22) $(git rev-parse e1cac72f)"
```

`before` is optional. When present, the arm64 instruction job counts each
listed commit in ancestry order (`stage-1` through `stage-13`) in addition to the
original control, candidate and reference. Use the same registry cache but
separate Cargo target directories for each revision in both jobs. A local
control/candidate probe once reused the control's binary when both source
archives shared a target directory; distinct directories revealed the change.
Archive each binary's SHA-256 with its revision, retaining only the binary
after each instruction-arm build to bound temporary disk use. The same
one-connection server exits after each sample so it writes a complete profile. The untraced peer
checks distinct replies and both opcodes on the default configuration, with
128, 256 and 512 counted exchanges after one warm exchange. Callgrind gives
exclusive function counts and strace separately gives syscall counts. The
`ws-instructions-aarch64` artifact keeps raw counts and both slopes per
function or syscall. Use `Ir/TOTAL` for the whole-server ratio, then rank by
exclusive late slope and inspect any body whose slopes differ by more than
5%. The Actions summary shows the same-arm early-to-late totals and the
unrounded 1.20× verdict for the four-byte binary train. It refuses a verdict
if either arm's total drifts by more than 5%, or if the late slope or raw
512-message count exceeds 0.25 receiving syscalls per train message. The
train must improve on one outstanding echo and have positive raw receive
counts; a zero late slope is valid when the message train already fits in a
fixed number of reads. This confirms read amortization, not the boundaries of
any particular TCP read. Do not use syscall counts as kernel instructions
or futex counts as all lock acquisitions.

The ref of the run gives the echo server, the peers and the rules; the library of
each arm comes from its own commit. The job builds the same post-upgrade server with
the unchanged lockfile, twice for each revision. Tungstenite is counted in the instruction job
and no longer timed. On each host the four arms rotate through ten rounds, each odd round in
the reverse order of the one before. Closed windows cover
4-byte binary and 64-byte text (single-frame), 4 KiB text and 64 KiB binary
(four input fragments); fixed demand uses two 1 kmsg/s peers with 64-byte
binary frames. All measurements use default protocol guards. The peer checks
every wire reply, counts verified messages, and timestamps each completed
reply at its receiving read, from batch launch or the paced target time.
Use the worse peer's p99 and the server process CPU clock for CPU/message.
No localhost timings on the development Mac are evidence for this screen.

The workflow archives `samples.csv` and compiler, architecture and source
identities. To judge the downloaded artifacts of all runs together:

```sh
python3 -B perf/ws_screen.py judge RUN1/ws-screen-*/samples.csv RUN2/ws-screen-*/samples.csv
```

These rules are fixed before the next run. The HTTP screens use the same ones:

1. The server has the first CPU and one worker. The second CPU, on x64 the other thread
   of that core, stays idle. The two peers have one CPU each of the other two. The
   screen does not measure work between workers.
2. A paced peer sleeps until 5% of the interval before a launch and spins for the rest.
   Its lag counts from the launch time or the end of the reply before, whichever is later.
   Latency counts from the launch time.
3. A round counts for no arm if a peer uses 80% of its CPU or more, has a p99 launch lag
   over 500 µs in `paced-64`, or if a build of the control misses 2,000 msg/s by more than
   3% there. A candidate that misses that load has failed.
4. A late start of the controller costs that sample, not the host.
5. There are four arms: two builds of the control and two of the candidate. Every build has
   its own source path, also on every host, so no result rests on one layout.
6. On one host the effect is the geometric mean of the two candidate builds over that of
   the two control builds, each build with its median over the valid rounds. A host counts
   with 8 valid rounds of 10.
7. The verdict is per case, metric and architecture, on the median over the hosts: 25 on each
   architecture for `paced-64` and 10 for every other case. The limits are those of the
   [criteria](#criteria-before-running).
8. No single host may be worse by more than 20%, whatever the median. The p99 of `paced-64` has
   no such cap, because a stall of a runner moves it by up to several times.
9. A cell, which is a case and a metric, passes if both architectures are within the limit and
   the cap with at least 90% of their hosts. With fewer hosts it is undecided, but a median or
   a host over its limit fails it at once.
10. Only undecided cells are repeated, on new hosts and at most twice (input `cases`). All
    results of all runs count together.
11. The branch may land when every cell passes. The screen judges a candidate only after it
    passed once with the control's own commit as the candidate.

By an estimate from the recorded rounds of [52977570858](https://github.com/mkusaka/ritsu/actions/runs/52977570858),
with build offsets borrowed from an HTTP/2 run, a screen without a change passes in 95.7% of
the cases and finds a CPU loss of 5% in 97.2%. It finds a p99 loss in 90% of the cases only from 7%.

That run used an earlier rule: three hosts, one build of each commit, and one host over a limit
failed the cell. It failed and stays failed (`72463da7` against `037f0dba`). `binary-65536-fragments`
had 0.943 times the messages/s, 1.061 times the CPU and 1.058 times the p99 on one of two Xeon
8573C hosts. The CPU was 0.971 to 1.014 on the four other decided hosts. x64 instructions
fell from 91,218 to 90,039 per message, and the append body is the same 136 instructions. For
one frame the ratio is 0.988 (88,939 to 87,856), without a verdict: the early slope of the
candidate is 93,540. The counts come from an emulated amd64 container and not from the binaries
of the runner. In a local build its loop lay in one 32-byte block in the control and crossed a 64-byte line in the
candidate. Whether that or noise caused the result is not known. All 12 other cells passed.

Run [52970109274](https://github.com/mkusaka/ritsu/actions/runs/52970109274) (`7703c7e8`, with the
flush constant, against `9719f8d6`) has no verdict and is replaced by 52977570858. It was cancelled
after all hosts had measured. On an Intel 6975P-C the client passed its limit in 47 of 64 samples of
`binary-4` and `text-64`. On the other five hosts these cases had 0.873 to 0.963 times the CPU.
`binary-65536-fragments` had 0.973 to 1.014 times the CPU and 0.968 to 1.033 times the p99, with a
duplicate over its limit on three of six hosts. The p99 of `paced-64` was 1.503 on one x64 host
and 0.973 to 1.017 on the others.

Up to that run the server had two CPUs and two workers, and one sample over a limit ended
the run without a verdict. In
[52940473142](https://github.com/mkusaka/ritsu/actions/runs/52940473142) the peers of
the small Ritsu cases reached 86% of their CPU on an Intel 6975P-C while the server used
1.9 CPUs. At the same client work per message, one server CPU leaves them at about 45%
(inferred, not measured). The results are not comparable with earlier runs.

`judge` prints the median and range of each cell by architecture and every host that lost rounds. Exit 1
means that a cell failed, exit 2 that none failed but one is undecided. It then prints the
cases to repeat. `environment.txt` names the CPU model; report it with each host. Exit 0 is
screen evidence for the cuts, not a finding that Tungstenite's different
guarantees are equivalent or that the correctness checks can be skipped.

## Fragment tail miss and next pilot

**The old miss stands.** [53121573351](https://github.com/mkusaka/ritsu/actions/runs/53121573351)
passed 14 of 15 cells. The x64 p99 median for `binary-65536-fragments` was
1.005, but three EPYC 7763 hosts exceeded 1.20. The clustering warrants a
follow-up; these runs do not separate a patch effect from layout or runner
noise. [53089023210](https://github.com/mkusaka/ritsu/actions/runs/53089023210)
passed 15 of 15 with the same revision in all four arms.

Of the 25 x64 jobs in each run, 8 (candidate) and 7 (calibration) were EPYC
7763s, 15 runner jobs in all. Only the first 10 jobs per architecture ran this
case. They included all three candidate hosts that missed and four calibration
7763s; all seven had ten valid rounds. Job numbers identify hosts within a run,
not physical machines across runs. Ratios below are min / median / max.
The within-round figures pair geometric means in the same round; the verdict
instead uses each arm's median first. `P2/P` is the second control over the first.

| Run and host group | Valid hosts | Host candidate/control | Host P2/P | Round candidate/control (over 1.20) | Round P2/P (over 1.20) |
| --- | ---: | --- | --- | --- | --- |
| Calibration, 7763 | 4 | .717/.929/1.030 | .759/.927/1.124 | .447/.970/1.769 (10/40) | .445/1.025/2.241 (10/40) |
| Calibration, other x64 | 6 | .997/1.013/1.022 | .999/1.008/1.032 | .833/1.016/1.165 (0/60) | .681/1.005/1.460 (3/60) |
| Calibration, ARM64 | 10 | .978/.995/1.025 | .955/.991/1.016 | .844/1.000/1.182 (0/100) | .758/.997/1.368 (3/100) |
| Candidate, 7763 | 3 | 1.312/1.356/1.397 | .517/.836/1.393 | .457/1.085/2.208 (10/30) | .456/.961/2.178 (7/30) |
| Candidate, other x64 | 7 | .971/.997/1.010 | .983/.998/1.022 | .736/.998/1.272 (4/70) | .625/1.005/1.422 (4/70) |
| Candidate, ARM64 | 10 | .968/.983/1.015 | .957/.998/1.025 | .820/.982/1.265 (1/99) | .874/.997/1.380 (1/99) |

On candidate hosts 1, 6 and 9 the host effects were 1.397, 1.312 and 1.356;
P2/P was .517, 1.393 and .836. Their median *paired-round* effects were 1.121,
1.030 and 1.139, with 2, 3 and 5 of ten rounds over 1.20. On calibration
7763 hosts 2, 3, 6 and 7 the host effects were .896, .963, .717 and 1.030,
with P2/P .759, 1.124, 1.022 and .831; 3, 3, 1 and 3 rounds crossed 1.20.
Candidate hosts 6 and 9 also lost throughput (0.918 and 0.911) and used more
CPU/message (1.099 and 1.110), outside the calibration 7763 ranges
(0.969–1.052 and 0.950–1.032). Those paired CPU and throughput metrics are
not independent on a busy server. Host 1 had neither loss: 1.010 and 0.989.
A real host-specific effect is plausible, but on each of hosts 1 and 6 the
candidate ratio is large partly because one control build had a much lower
p99 (382 vs 739 µs and 411 vs 573 µs, respectively).

**Cap calibration.** The assigned unchanged pair crossed the cap on 0/20
hosts. Recompute the host ratio for each of the six ways to label two of its
four unchanged-build medians as candidate. This produces 5/24 cap crossings
on 7763s, 5/60 on x64 and 0/60 on ARM64. Swapping only the original labels
would already refuse one x64 host (.717 inverted). This is a flaw in using
one unconfirmed host as a verdict: under independent uniform relabeling on
this fixed x64 host mix, the chance of at least one cap crossing is 65.3%.
Neither the six assignments nor the ten rounds are independent host samples;
the estimate assumes exchangeability and may not transfer to other runner
pools. It is not the observed failure rate of unchanged builds.

**Proposal for future screens only; neither verdict is changed.** Keep
1.20 but confirm a host cap crossing in a second independently built and
rotated block on that host; a disagreement is undecided, never a pass. Retain
the architecture median rule. On the fixed calibration mix the independent
block model lowers the cap-only false-miss estimate from 65.3% to 29.1%; for
a true 35% increase on one randomly selected calibration 7763 it lowers
cap-only detection at that host from 66.7% to 45.8%. The architecture median
alone detects a uniform 7% x64 loss in 97.7% of 100,000 simulated relabelings
(seed 7763); it is not a guard for a loss isolated to one host. These are
power estimates conditional on four calibration 7763s and optimistic about
independence of subsequent blocks, not evidence to waive an existing miss.
Collect a fresh calibration before using this rule for adoption.

### Message path and repair

One ready message occupies 65,568 input bytes (four 16,384-byte payloads and
four 8-byte masked headers) and 65,546 output bytes (one 65,536-byte payload
and a 10-byte header). Manually polling the application echo with a counting
waker and a scripted stream gave the same sequence on both old revisions and
both arms of the repair comparison: four reads of 16,384 bytes and a read of
32, then one write and one flush, in one poll and with no wake. At depth four
the reads crossed message boundaries: 5, 4, 4 and 4 before the respective
replies; still one write and flush each, one poll and zero wakes on the ready
stream. The script compared the complete wire reply, using distinct bytes for
each fragment and each message. This rules out a fixed additional turn or a
fragment/reply reordering on the ready path, not different wake behavior when
TCP blocks.

Both revisions fuse the unmask and append into the message vector, then copy
the message into the unmasked reply vector. Chunk installation moves that
buffer, not another 64 KiB payload. Vector growth can still move old data.
The short binary decoder applies only to a complete short final frame, not
these four extended headers. The candidate's buffered receive and ready
flush change where they branch and wait, not the order observed here. The
previous x64 assembly observation leaves instruction placement plausible;
these runs do not establish an instruction-cache, scheduler or copy cause.
The next candidate keeps the short path and the existing large-frame loops;
it changes the frame-work meter, not the echo order or buffer ownership.

Receives and blocked-send reads charge non-data bytes separately and yield
at the 16 KiB threshold, with at most a further partial decode step before the
check. Cap each decode offer at 16 KiB even if a configured read or a supplied
handshake suffix is larger. The four large input frames contribute only 32
bytes to the meter, so one such message cannot cause a turn by itself.
The liveness regression measured 480,006 input bytes in one poll on
`72463da7` (test exit 101), outside its 32 KiB bound; it passes with the
repair. See the [proof boundary and tests](websocket-proof.md#decoder-invariant-and-scope).
The ready poll result also held under the local executor's normal cooperative
budget for the repaired pair.

For the count, build the same `ws_screen` in isolated targets with stable
1.101.0, release, the matched lockfile and `-C force-unwind-tables=yes`. Run
`ritsu --once` under Callgrind 3.24 and, separately, `strace -f -yy -e
trace=recvfrom,sendto` on Linux ARM64. Use the `ws_screen.py` fixtures,
alternating the two byte-exact batches after a warm batch, with 32/64/128
batches for the four-fragment case and 16/32/64 for the four-byte case
(64 messages per small batch). These are local loopback counts, not p99
measurements or runs on a 7763.

| Revisions | Four-fragment Ir/message, early → late | Four-byte train Ir/message, early → late |
| --- | ---: | ---: |
| `037f0dba` | 63,227 → 64,807 | 3,536 → 3,505 |
| `72463da7` | 62,194 → 67,546 (unstable) | 2,118 → 2,177 |
| `317bd740` (merged main control) | 66,402 → 64,247 | 3,538 → 3,547 |
| Repaired candidate | 63,942 → 64,281 | 2,151 → 2,077 |

For the repaired pair the late fragment count is +0.05%, and four-byte work
is −41%. The old fragment candidate's slopes disagreed by 7.9%, so its late
+4.2% is not a stable instruction regression. At 512 counted plus four warm
messages, all four arms separately traced 2,193 successful receives and 516
writes, 33,833,088 in / 33,821,736 out, or 4.25 successful reads and 1 write
per batched message. The exact pair logged 3 vs 6 receive calls that would
block; an earlier build pass logged 197 vs 143. These are not counts of task
wakes: TCP scheduling, readiness and the tracer can all affect them. The
combination is enough for the micro gate, not for adopting the candidate.

### Run order and verdict fixed before dispatch

1. Micro check first: compare both old revisions to each other, and the new
   exact main control to the candidate with the turn repair. Check a warmed
   depth-four exchange and the four-byte train on official stable 1.101.0.
   Count server instructions and stream calls; separately exercise the
   four-fragment exchange with exact 16 KiB reads and a ready write, observing
   task polls, wakes, byte counts and reply order. Predict no added bulk copy,
   no extra ready-path I/O, and no additional task turn for one large message.
   Stop for a wire mismatch, additional ready-path calls/turns or a stable
   instruction increase above 5% against the corresponding control. A noisy
   slope does not support an instruction claim. These are not timing results.
2. Dispatch `websocket-cost.yml` on `perf/websocket-fragments`, without
   `before`, with `cases=binary-65536-fragments` and the merged main revision
   as both `present` and `candidate`. Only the first ten jobs on each of the
   two free runner architectures run. Require exit 0 in all three metrics.
3. Only after that calibration passes, dispatch the same case with the same
   `present` and the exact repaired commit as `candidate`. Use the unchanged
   rules above, including 1.20 per host, +5% median p99, +3% CPU/message,
   −3% throughput and at least nine valid hosts per architecture. Require exit
   0 in all three metrics. No repeat on a miss; do not proceed on undecided.
4. Only if both pilots pass, run the full calibration and then the full
   candidate screen with those same immutable revisions and the original
   15-cell rules. Check the other 14 cells again; their historical passes
   do not transfer to the repaired revision.

### Passing screen and integration

Under the unchanged rules both pilots passed 3/3 ([calibration](https://github.com/mkusaka/ritsu/actions/runs/53134597485),
[candidate](https://github.com/mkusaka/ritsu/actions/runs/53136951755)). The
[full calibration](https://github.com/mkusaka/ritsu/actions/runs/53139430200)
and [repaired candidate](https://github.com/mkusaka/ritsu/actions/runs/53148212025)
each passed 15/15. The screened revisions were `32f659d0` against `317bd740`.
Four-byte throughput rose 5.4% on x64 and 11.8% on ARM64. The 64 KiB fragment
p99 was 1.012× median and 1.075× worst on x64, 1.011× and 1.049× on ARM64.
Only one EPYC 7763 host ran that cell in the passing candidate screen; its
p99 ratio was 0.732. The old miss still stands and its cause is unknown.
In the old calibration, unchanged builds crossed the 20% single-host cap in
5 of 24 relabelings on that CPU, not 5 of 24 independent trials. This
motivates the future proposal above, not a rule change. The screen may miss
p99 losses below 7% and does not measure contention between server workers.

The merge of `04394199` keeps the measured paths. Repeating the same ARM64
micro check against `32f659d0` with separate stable 1.101.0 builds preserved
four 16 KiB reads plus 32 bytes, one 65,546-byte write, one flush, one poll
and zero wakes for a ready message. Depth four still takes 17 reads, four
writes and flushes, and one poll with zero wakes, with identical reply bytes
and order. At 512 counted plus four warm messages, `strace` saw 2,193
successful receives before and 2,193–2,194 after, with 516 writes and exact
byte totals in all trials. Read retries varied on both builds.

| Trial | Fragment Ir/message before → after (early, late) | Four-byte train Ir/message before → after (early, late) |
| --- | --- | --- |
| 1 | (66,492, 61,260) → (64,058, 67,399) | (2,112, 2,144) → (2,103, 2,126) |
| 2 (reverse measurement order) | (63,826, 67,514) → (62,042, 68,026) | (2,093, 2,126) → (2,121, 2,123) |
| 3 | (67,019, 66,534) → (63,959, 66,714) | (2,112, 2,128) → (2,110, 2,096) |

Trials 1 and 2 have over 5% fragment slope drift on at least one arm.
The stable paired trial gives +0.27% fragment instructions, and the small
train's median late count moves from 2,128 to 2,123 (−0.24%). This is within
the observed micro-check noise, not a new hosted timing result. The main
change to `again` applies to expiry retries; the ready-path check does not
compare those schedules. No new timing screen was run for this merge.
