# HTTP/1.1 request cost

## Criteria before counting

Count server-only work with a warmed loopback connection, TCP_NODELAY, one
outstanding request and default limits. Test GET with 1, 10 and 30 fields
(including Host), a fixed 1 KiB POST consumed by the handler, and a fixed
1 KiB reply. Verify replies and uploads; use the same fixture and stable
compiler for each revision. Compare slopes `(Ir256−Ir128)/128` and
`(Ir512−Ir256)/256`, marking differences over 5%. Rank exclusive emitted
functions to avoid double counting. An inlined function is part of its caller;
a shared `memcpy` count does not identify its caller. Use the 32-request
train only as a cross-check against the earlier WebSocket report, not as the
serial baseline.

Preserve framing, request limits, idle probing, every wait on incomplete
input, response backpressure, cancellation, and wire output. Look for work
that is redundant once the message is ready, repeated passes over ordinary
fields, and formatting or allocation not needed for common responses.
Unchanged counts for a body reject the corresponding saving prediction;
instructions alone cannot approve a cut. In particular, the earlier
[HTTP/1 proof cost trial](http-framing.md#http1-proof-costs) and its follow-ups
showed that lower instruction counts do not reliably lower CPU cost.

The original adoption rule called for a paired free Linux screen on three x64 and three ARM64
hosts, comparing the candidate, an otherwise identical current-code control,
its binary duplicate, the actual main revision, and Hyper/Tokio. Rotate
arms within hosts. Report throughput, process CPU per verified request and
end-to-end p99 under a repeated comparable load as well as a windowed load.
A duplicate outside ±3% throughput/CPU or ±5% p99, incorrect replies,
client saturation, missing rows, or missed offered-load windows yields no
verdict. On each host do not accept a CPU or throughput regression over 3%
or p99 regression over 5% versus the matched control, and require a benefit
past one of those thresholds in the same cell on both architectures. Main
and Hyper show context, not a substitute for the matched control.

## Server-only counts and function ranks

The counted control is `27336747` (before these HTTP cuts). Linux ARM64,
Rust 1.101.0, Valgrind 3.24.0; release with a non-PIE executable and unwind
tables, one warm exchange, then 128/256/512 replies. The same validating
peer runs outside Callgrind. `*` marks a change over 5% between the early
and late slopes. These are executed user-space instructions, not CPU time.

| Case, one outstanding | Ritsu early → late | Hyper/Tokio early → late | Ritsu minus reference, late |
| --- | ---: | ---: | ---: |
| GET, 1 field | 9,867 → 9,779 | 7,566 → 7,625 | +2,154 |
| GET, 10 fields | 18,486 → 17,195* | 16,422 → 15,893 | +1,302 |
| GET, 30 fields | 36,062 → 35,951 | 39,354 → 39,384 | −3,433 |
| POST, 1 KiB | 13,725 → 14,132 | 12,080 → 12,110 | +2,022 |
| GET, 1 KiB reply | 10,099 → 11,598* | 8,149 → 8,207 | +3,391 |

Top eight emitted bodies per arm, in descending late Ir/request (`*` has
its own unstable slope). `Submitted` includes inlined server/runtime code;
`handler poll` includes the fixture and inlined body/response operations.
Names below are abbreviated; allocator and memory bodies are exclusive, not
charges to particular callers.

| Case | Ritsu | Hyper/Tokio |
| --- | --- | --- |
| GET 1 | `memset` 605*, `Submitted::poll` 548, `memcpy` 471, `head_line` 450, `RequestParser::parse` 436, `Limit::timer` 358, `commit_field` 295, `free` 287 | `free` 433, `Server::parse` 405, `Server::encode` 304, worker `Context::run` 287, `malloc` 284, `Buffered::poll_flush` 223, `httparse::parse_headers_iter_uninit` 219, `Registration::poll_ready` 164 |
| GET 10 | `commit_field` 3,562, `head_line` 2,295, `RequestParser::parse` 2,060, `memcpy` 621, `Head::feed` 572, `Submitted::poll` 545, `memset` 504*, `Items::next` 408 | `httparse::parse_headers_iter_uninit` 1,554, `free` 1,269, `Server::parse` 1,143, `HeaderMap::append` 1,010, `malloc` 800, `HeaderName::from_bytes` 793, `_int_malloc` 534*, `hash_elem_using` 528 |
| GET 30 | `commit_field` 10,822, `head_line` 6,395, `RequestParser::parse` 5,660, `Head::feed` 1,452, `Items::next` 1,168, `memcpy` 965, `memset` 611*, `Submitted::poll` 549 | `httparse::parse_headers_iter_uninit` 4,534, `_int_malloc` 4,137, `HeaderMap::append` 3,020, `free` 2,990, `Server::parse` 2,783, `HeaderName::from_bytes` 2,433, `malloc` 1,992, `_int_free_chunk` 1,599 |
| POST 1 KiB | `memcpy` 746, `commit_field` 740, handler poll 682, `memset` 655*, `head_line` 643, `RequestParser::parse` 619, `Submitted::poll` 551, `_int_malloc` 538 | `Server::parse` 589, `free` 546, worker `Context::run` 419*, `httparse::parse_headers_iter_uninit` 353, `bcmp` 347, `malloc` 336, `Dispatcher::poll_catch` 309*, `Server::encode` 304 |
| Reply 1 KiB | `memset` 965*, `Submitted::poll` 571*, `memcpy` 462, `RequestParser::parse` 454, `head_line` 435, `free` 385, `Limit::timer` 363, `Instant::now` 302* | `free` 431, `Server::parse` 405, `Server::encode` 334, `Buffered::poll_flush` 307, worker `Context::run` 301*, `malloc` 284, `httparse::parse_headers_iter_uninit` 219, `Dispatcher::poll_write` 196 |

The 30-field case reverses the gap with these distinct, nonstandard names:
Hyper spends more on name conversion, hash table insertion and allocation.
Do not generalize this to 30 standard names, repeated names or other value
sizes. The 1 KiB upload includes `bcmp` of the accepted bytes on both sides
(Ritsu 361, Hyper 347); it is fixture work, not framing. The large swing in
Ritsu's 1 KiB reply totals does not appear in its parse or field loops. I/O
poll boundaries, internal initialization and scheduling vary; count changes
in this cell require the strongest caveat. Only the free screen can judge the
combined change.

## What the functions pay for

The reference is [Hyper 1.13.1](https://docs.rs/crate/hyper/1.13.1/source/)
with [httparse 1.10.1](https://docs.rs/crate/httparse/1.10.1/source/) on Tokio.
The default builder is used without a `Timer`, as in the earlier comparison.
These are not equivalent configurations:

| Ritsu path | Work and guarantee | Reference path and differences |
| --- | --- | --- |
| `head_size`, `head_line`, `copy_plain`, `scan::Head::read_head` | Bounded reservation and line collection with exact consumed prefixes and a latched first error, including across a split CRLF. Default 8 KiB start/field lines, 64 KiB combined, 100 fields. A pending CR counts as a partial head. | `Buffered::parse` and `Server::parse` use httparse over the contiguous read buffer, with a partial-read precheck, and httparse uses target-selected vector scans. There are 100 headers by default, a URI length bound and an adaptive buffer with a 417,792-byte default cap instead of these particular head/line quotas. httparse's default request syntax handles LF as well as CRLF; it still rejects bad field syntax, obs-fold and space before the colon. |
| `commit_field`, `valid_value`, packed `matches_name` and `Entries::split` | Validate names, trim and check values, preserve order and use packed records. One head buffer, not an allocation per field. The scanner appends bytes behind the prior fields then writes the prefix in place. | `record_header_indices` records offsets from borrowed httparse slices into inline scratch space; `BytesMut::split_to().freeze()` and `HeaderValue` share bytes. Hyper converts names, constructs/reuses a `HeaderMap` and computes connection/framing flags while inserting. It avoids Ritsu's owned per-field payload copies; it still pays for indexing, normalization and container work. |
| `request_line`, `valid_host`, `RequestParser::parse`, `declared::{declared, content_length}` | Validate method, version, target, single Host for HTTP/1.1 and authority agreement. Resolve ordered duplicate decimal lengths, require sole plain chunked coding, reject CL+TE, and fail on conflicting or invalid lengths. Connection/expectation selection is separate. | `Server::parse` converts the method and shared URI and checks the standard framing fields while building the map; it does not enforce the same Host count/agreement. It rejects differing encountered lengths before TE, rejects TE on HTTP/1.0, and requires a final chunked coding, but uses TE precedence, drops CL and disables keep-alive for CL+TE instead of rejecting the request. It does not impose Ritsu's single-coding decision; individual request CL values in this version use a decimal-only parser, not Ritsu's unanimous comma-list acceptance. These are policy differences, not exploit claims. |
| `Take`/`BodyDecoder::decode`, `Core::read`, and transport copy | Preserve the exact fixed or chunked body boundary and next request. Apply 1 MiB default request-body cap, chunk line/extension/trailer bounds, per-piece/total/minimum receive rates, and bounded unread-body drain. The POST handler here uses a stack buffer; fixed-body bytes are copied into it. | `Decoder::decode` and `Incoming::poll_frame` deliver `Bytes` pieces; the handler checks them directly. Hyper checks framing lengths and has chunk-extension and trailer limits (see `decode.rs`); its default connection path has no application upload cap, equivalent minimum rates, or total body-wait policy. |
| `encode_dated_response`, `outgoing::write_head`, `write_length`, and copy/allocator bodies | Guard against injected or application-managed framing fields and emit one wire boundary. Date text is already cached per thread per wall-clock second; lengths and status normally format into the reused output. Unknown status codes still use their original generic representation. The public native response owns a `Vec` for the 1 KiB download. | `Server::encode` has a `200 OK` fast path, caches date text, uses a finite write-buffer queue and can send a static `Bytes` body separately. The 1 KiB reply includes this public body-ownership difference, not only the wire encoder. |
| `Limit::timer`, `Limited::poll`, `Instant::now`, `Core::next_head`/`drain`, `Transport::send`/`resume`, `write_once` | Idle, partial head and drain windows; response progress and rate charge over short writes, interrupted retries and final flush. Ready waits may still prepare/drop a timer without registering it. The idle-close probe still distinguishes an interrupted poll from silence. Connection age and close linger remain. | `Connection::poll`, `Dispatcher::poll_write` and `Buffered::poll_flush` drive asynchronous read/write state. Hyper's nominal 30 s header wait needs an installed `Timer`; this fixture installs none. There are no matching idle, age, drain/linger, body-rate or write-stall bounds on this path by default. Tokio still pays for readiness and runtime scheduling. |

The profile cannot assign the whole gap to safety checks: indexing, ownership,
copying, inlining, user handler and runtime paths all participate. The earlier
same-harness [TCP/WebSocket analysis](websocket-cost.md) distinguishes transport
from protocol work; this lane does not change either runtime's TCP driver.

## Cut 1: no watchdog for an already complete head or fixed body

The initial parse runs before the existing partial-head timeout. If it
already has a complete head, pass that result through the same `Scanning`
permit without constructing a timer. For `remaining() == Some(0)`, the fixed
body decoder is proved to produce End without consuming input, mutating the
body, or charging the drain budget. Use the same shutdown/reuse decision
without starting the drain watchdog. The guard does not generalize to chunked
bodies. Partial heads (including split CR), unfinished bodies, idle probing,
and all write/flush/close waits keep their own deadlines. A zero-deadline test
exercises an already-ready fixed upload followed by a pipelined request.

| Case | Control Ir, early → late | Cut 1 Ir, early → late | `Limit::timer` before → after, late |
| --- | ---: | ---: | ---: |
| GET 1 | 9,867 → 9,779 | 9,882 → 8,541* | 358 → 213 |
| GET 10 | 18,486 → 17,195* | 17,044 → 17,280 | 356 → 217 |
| GET 30 | 36,062 → 35,951 | 34,654 → 35,635 | 358 → 217 |
| POST 1 KiB | 13,725 → 14,132 | 14,175 → 13,755 | 499 → 358 |
| Reply 1 KiB | 10,099 → 11,598* | 10,203 → 8,418* | 363 → 212 |

Timer setup cuts about 140–151 exclusive instructions in every late cell.
It does not establish a whole-server reduction of thousands in the noisy
cells, or remove any timer enrollment for a peer that can actually block.

## Cut 2: skip header passes that cannot change the decision

Visit ordinary packed fields just once for framing, up to the first length
or transfer-coding field; an unframed head finishes that pass at the end.
Verus checks that the returned suffix has exactly both original lists of
comma components, in order. Keep both existing folds on that suffix so
numeric errors, CL+TE, version and coding decisions retain their precedence.
The protocol corpus checks mixed-case matching and length-error precedence
at every split. The server now checks body completion before looking for
`Expect`; a bodiless request did not have an active expectation before the
change either, while the body-bearing continuation/rejection tests still
exercise the full path.

| Case | Cut 1 Ir, early → late | Cut 2 Ir, early → late | `Items::next`, before → after, late |
| --- | ---: | ---: | ---: |
| GET 1 | 9,882 → 8,541* | 8,873 → 9,465* | 66 → 24 |
| GET 10 | 17,044 → 17,280 | 16,704 → 16,781 | 408 → 24 |
| GET 30 | 34,654 → 35,635 | 34,125 → 33,875 | 1,168 → 24 |
| POST 1 KiB | 14,175 → 13,755 | 13,298 → 13,493 | 366 → 328 |
| Reply 1 KiB | 10,203 → 8,418* | 9,043 → 9,392 | 66 → 24 |

Some of the removed iterator work now appears in the caller. At 30 fields
`Headers::contains` also falls from 508 to 14, and the two totals both fall.
The short cells move in opposite directions between slopes; their whole-server
change is unresolved. The request parser's line scanner, packed representation,
and allocation behavior are unchanged.

## Cut 3: prepare the common status and zero-length bytes

Pass the static `HTTP/1.1 200 OK` line to the same checked dated writer and
use a fixed zero and two CRLF pairs for `Content-Length: 0`. Other statuses,
lengths and the validation and ordering of supplied fields use the same
paths. The Verus `write_length` postcondition still requires the exact
rendered length field and final blank; the dated adapter has wire assertions
for both an automatic and an application-supplied Date. Date text was already
cached per thread and second: keep the same freshness rule and avoid a second
cache or an unverified complete-response bypass.

| Case | Cut 2 Ir, early → late | Cut 3 Ir, early → late | Combined late change vs control |
| --- | ---: | ---: | ---: |
| GET 1 | 8,873 → 9,465* | 8,471 → 8,545 | −1,234 (−12.6%) |
| GET 10 | 16,704 → 16,781 | 17,000 → 16,272 | −923 (−5.4%; control noisy) |
| GET 30 | 34,125 → 33,875 | 33,899 → 34,084 | −1,867 (−5.2%) |
| POST 1 KiB | 13,298 → 13,493 | 13,558 → 13,327 | −805 (−5.7%) |
| Reply 1 KiB | 9,043 → 9,392 | 9,230 → 9,058 | −2,540 (−21.9%; control noisy) |

In every cell `encode_dated_response` goes **75 → 61** and its dated
`outgoing::write_head` **164 → 132** late Ir. `write_length` plus the
formerly separate `write_number` goes **92 → 41** for zero and **130 → 111**
for 1 KiB. The three bodies therefore remove **97** instructions when the
reply is empty and **65** for the 1 KiB reply. Except for the one-field GET,
the whole-server slopes for this cut disagree in sign; quote the local
function saving, not a throughput or total-cost win for the cut by itself.

## What stays and what decides

The scanner already compares eight-byte blocks in verified safe code before
its first-delimiter fallback, and headers already pack fields without a
per-field heap object. Do not replace either with an unproved scanner or a
second index. `refill` and `sent_all` clear the connection's retained input and
output lengths; `relax` gives back allocations over 1 KiB when empty without
losing over-read bytes. The parser hands its packed buffer to an owned `RequestHead`;
reclaiming it from an asynchronously moved exchange would change ownership and
retention, so this lane does not do that. A single deadline across distinct
waits would change the service contract. These cuts remove needless setup,
not the independent idle, receive, drain or write budgets.

The depth-32 GET/1 cross-check gave **8,115 → 8,008** Ritsu and
**4,103 → 4,169** Hyper/Tokio instructions. It is closer to the earlier
8,041/3,946 train than the depth-one comparison, but uses this fixture and
revision. More idle/readiness transitions are part of depth one; the difference
between the two loads is not a parser-only measurement.

The first two paired screens ([52933264994](https://github.com/mkusaka/ritsu/actions/runs/52933264994),
[52933268859](https://github.com/mkusaka/ritsu/actions/runs/52933268859)) gave no verdict.
[52976760335](https://github.com/mkusaka/ritsu/actions/runs/52976760335) failed under its
original rule in ARM64 CPU/request for get1-paced and post1k-paced. See the
[screen report and current rule](https://github.com/mkusaka/ritsu/blob/2841a283158fec363b2616172795ea362354d1d5fc13accfec3a8234296c8860/docs/http2-measure.md#request-cost-screens-one-method-for-http11-and-http2).
The rule uses two builds per arm and requires an ancestral matched control.
For the integration screen, use `9e9858540e8244176c5aa436dda851dbf9359af54e9f68b0a8415d4d489016c6`
(main) as the control. Dispatch two runs from `perf/screen-client`: one with
that same commit as the candidate to calibrate the rule and one with the exact
`integrate/http1-land` commit that passed `check.sh affected`. The runs may
measure in parallel, but judge the calibration first. The integration verdict
counts only if the calibration passes. Judge each pair separately, pooling
only its own repeats of undecided cases.

The calibration and exact HTTP/1.1 landing tip each passed all 36 cells; see
[the verdict table](http2-measure.md#final-paired-screen-verdicts). The estimated
90% detection threshold for p99 losses is 7%, so smaller losses may go
undetected. Neither local smoke nor instruction counts are timing evidence.

## Review with planted faults

Of 30 faults planted in a copy of the merge, 29 fail a test on the final
candidate. Three needed a new test: a relative limit that starts after the
first poll (`both_limits_count_the_time_inside_the_first_poll`), a retried
write charged twice (`interrupted_writes_do_not_restart_the_progress_timeout`,
10 s case), and an exchange that ends on another thread
(`an_exchange_that_ends_on_another_thread_always_returns`). One survives:
under test-clock an absolute limit may build its timer after the first poll.
No observable difference was found because that clock cannot move within a
poll. The status line is compared with the general encoder for all 500 statuses.

## Shape follow-up: flush before the next handler

**Decision:** keep one flush per complete response, even with another head
already buffered. Measure depth one (closed loop) and depth 32 (send all
before reading) separately. The existing depth-16 `window` and offered-load
`paced` cells remain regression controls. For server-only instructions, use
the same executable fixture, warmup, 128/256/512 slopes and 5% stability
rule above on Linux. The goal is at most 1.10× the matched Hyper total in
**both** depths, not a mean across cells. Apply the existing throughput,
CPU, p99, correctness and duplicate gates independently of that goal.

Hyper 1.13.1's default `pipeline_flush` is **false**. Its dispatcher loops up
to 16 times, calling `poll_read`, `poll_write` and `poll_flush` each pass;
`wants_read_again` continues buffered work without a wake or a new task poll.
Its optional `Buffered::poll_flush` suppresses writes while `read_buf` is
nonempty. That option is not the measured fixture and cannot explain the
whole difference. It can leave the first completed reply in user space while
the next handler waits. Even flushing when that handler returns Pending is
too late: its first poll can do synchronous work, and it can depend on a
client that is waiting for the previous reply. A partial incoming head can
cause the same dependency. Keep the existing ordering: flush the earlier
reply, make the existing close/drain/reuse decision, then enter any later
handler. This also keeps write limits local to each response, bounds output
retention and avoids a new cancellation point carrying prior output.

With 32 heads ready and an always-ready writer, predict 32 transport writes
and 32 flushes for the small replies (not 32 connection polls or wakes).
A read-buffer-driven batch might use one write and flush on that input, but
fails the ordering requirement. Short writes add attempts, and a blocked
write/flush must retain the same deadline and prevent dispatch of a later
request. Keep the framing decoder, reuse gate, cancellation poison, half-close
and linger unchanged. Test the two-handler ordering on a transport where
bytes are not visible until flush. No new retained output or handler storage.

The paired screen runs the new closed-loop cells with the same two verified
peers, all five arms, and the original duplicate/reproducibility checks. Once
the timing window is over, the first ARM64 job profiles `present`, `candidate`
and Hyper on a separate one-connection run. Each arm builds in its own
Cargo target directory; the screen records executable hashes and rejects
an identical candidate and matched control. The timing duplicate still uses
the exact control binary.

The profile saves raw Callgrind instruction and call-edge data, exclusive
function annotations and an independent syscall summary per sample. The
`depth-1-*` and `depth-32-*` TSVs subtract the samples per printed function
name and per syscall, showing both slopes and the late candidate-minus-control
and candidate-minus-Hyper differences. A missing row contributes zero;
inspect the raw profiles when a symbol is renamed, merged or inlined. Count
`writev` and socket sends, not `poll_flush` invocations; traced calls include
errors and retries. Do not attribute inlined costs or count a poll as a wake.
The instruction summary marks both ratios independently and withholds a
verdict on slope drift. It does not replace the paired adoption gate.

### Where the train difference comes from

The older same-fixture train reduces Hyper's late total by **3,456** relative
to serial, but Ritsu's by only **1,771** (`27336747` on both Ritsu rows).
This widens the observed gap by **1,685**; it does not prove that a specific
number of wakes or writes accounts for the change. The train function ranks
below are from the separate [WebSocket-cost run](websocket-cost.md#http11-where-to-look-next),
whose totals were 8,041/3,946 rather than 8,008/4,169. Serial self counts are
from the one-field row above. These are rankings, not additive subsystem
budgets.

| Cost | Serial evidence | Train evidence and what remains |
| --- | --- | --- |
| Polls/wakes | Ritsu `Submitted::poll` 548 (includes inline work); Hyper worker `Context::run` 287 and `Registration::poll_ready` 164 | Native harness poll 481 (also includes inline work); a buffered head skips `Core::next_head`'s idle read/race. Hyper `Connection::poll` 216 and `Dispatcher::poll_write` 135; it loops on `wants_read_again`. A ready write doesn't enqueue a fresh connection poll on either arm. Ritsu `Desk::settle` did call `Notify::notify_one` even for a same-task return; that leaves a permit, not a scheduler wake. Arc/lock work and kernel readiness calls are distinct. |
| Writes/flush | Hyper `Buffered::poll_flush` 223; Ritsu `Transport::resume` enters `write_once` and then bounded `flush_stream` | Hyper `Buffered::poll_flush` 191. Neither default skips flush just because the next request is buffered; successful small Ritsu replies still take a write and flush call each. Native TCP's stream flush is a no-op, not a second syscall. |
| Timers | Ritsu `Limit::timer` 358 before the first three cuts, 213 after cut 1 | Ritsu `Limit::timer` 238 and `Instant::now` 233 in the older train. No per-head idle timer for most buffered requests, but age/date checks, response write/rate limits and flush remain. Hyper's fixture installs no idle/header timer. Ready construction isn't the same as enrollment. |
| Head/body/response objects | `head_line` 450, `RequestParser::parse` 436 and `commit_field` 295; Hyper `Server::parse` 405, `Server::encode` 304 and `httparse::parse_headers_iter_uninit` 219 | The same three native parser bodies rank 468/436/295, Hyper 405/304/213. Fixed empty `BodyDecoder` and `Response::new` have no payload allocation; the body ownership gap is visible on 1 KiB, not the empty reply. Strict framing, quotas and Host validation still apply at depth 32. |
| Allocations/copies | Ritsu `memcpy` 471, `free` 287, `memset` 605 (unstable); Hyper `free` 433 and `malloc` 284 | Ritsu `memcpy` 492 and `free` 282, Hyper `free` 288 and `malloc` 165. Ritsu moves a validated owned request from parser to exchange, and boxes each guarded handler; Hyper shares slices of the input and keeps its service future in the dispatcher. The shared allocator and copy symbols cannot distinguish the callers without call edges. |
| Handler future | Native `guarded` pins a boxed future; its poll includes inlined response work and its drop has a panic boundary | Boxing once per handler and loan settlement remain per-request even if several handlers run in one connection poll. Moving large handlers into the connection frame would inflate idle storage; moving a future after an opportunistic first poll would violate pinning. Hyper's `poll_write` includes its service/body path, not a standalone handler measurement. |

At the 1.10× target the historical serial row after the three cuts needs
at least **158** more instructions removed (8,545 vs a ceiling of 8,387.5).
The historical raw train would need at least **3,423** removed (8,008 vs
4,585.9). The latter is not a measured post-cut baseline. These budgets
make the residual risk explicit: removing one-slice gather bookkeeping,
ready timer setup and unneeded notifications is not a demonstrated 43%
train saving. No extra request is admitted just to approach the target.

### One contiguous socket write

An empty body doesn't need appending or querying `is_write_vectored`.
`Transport::resume` still offers the same one slice; `TcpStream` and
`UnixStream` use a scalar write in that case, inside the same `write_with`
readiness operation with the same cancellation behavior. Two actual slices
still use the gather path. Predict a syscall substitution, not fewer
syscalls: 32 `send`-family calls replace 32 `writev` calls on a ready native
train (and one per serial reply); other userspace transports need no change.
Putting separate scalar/vectored async state in HTTP instead would carry more
suspension state and duplicate the transport selection. No new socket,
connection or async state fields; the same sender cursor proof applies to
the reported prefix. The socket test checks both paths before a half close.

### Start the write deadline at the blocked-time sample

Pass `start.checked_add(limit)` to the existing absolute timeout for each
write attempt and flush. `start` is already sampled immediately before that
operation to charge response pacing. On the system clock a ready operation
no longer takes a second start sample or constructs/drops a `Timer`;
predict two of each removed per ready empty response (64 on a ready train).
The same clock and duration arm the timer when an operation waits. The
deadline begins slightly earlier, not later; checked-add overflow still means
no representable deadline, and zero budget still polls the operation first.
`Pace::limit` and its proof are unchanged, including progress credit and the
budget for interrupted retries. This does not coalesce write and flush
limits, suppress a real timer wake, or change transport cancellation state.
A blocked write or flush must time out without dispatching the buffered
successor. The separate flush-visibility check enters a handler that never
completes; it sees the first response already on the wire.

The clock implementation, timer enrollment and transport polls remain
trusted boundaries of the HTTP proof. The tests exercise the composition;
they are not an end-to-end liveness proof.

### Notify only a collector that might wait

`Slot` distinguishes `Lent` from `Waiting` in the existing discriminant.
On a vacant collection attempt, mark `Waiting` under the lock that guards
settlement. Settlement stores `Returned` or `Taken` under the same lock and
notifies outside it only if it observed `Waiting`. Settlement before the
first collection is consumed directly; after a vacant collection it either
wakes the waiter or sets a sticky signal before registration. Repeated checks
cannot mint a second core. The `handoff` proof checks the shared steps for
both delivery orders and arbitrarily many vacant checks. It assumes the
mutex serializes those steps and `Notify` keeps and delivers that signal.

Predict **one fewer call to `Notify::notify_one` and its lock per ordinary
request**, not a reduction of one scheduler wake. In a ready 32-request
train this saves 32 calls. A handler that moves the exchange and returns
first still has a notification path; cancellation still drops the collector
without revoking an outstanding loan. No new heap object, idle state or
retained buffer.

### Rejected: pin the handler without the forwarding future

The trial moved the handler factory into the panic boundary before boxing
its result, removing the forwarding async block but retaining one guarded
box. The synchronous-constructor and poll-panic tests passed. However, the
stable debug `idle_memory` allocation check on macOS reported **15,728**
live requested bytes per HTTP/1.1 connection with the trial, versus
**15,209** with the other lane cuts and **15,224** at the matched control
(`78540b86`). That is **519 more** than without the trial; the HTTP/2 control
row stayed at 40,961. The admission ceiling alone would not catch that
increase. Restore the forwarding block and keep the existing ownership and
panic boundary. These are allocation counts, not timing or a claim that a
particular future field accounts for every measured byte.

After restoring the forwarding block, compare separately built stable debug
`idle_memory` test binaries at `78540b86` and the retained candidate. Twelve
alternating runs gave medians of 15,264 and 15,200 live bytes per connection
(paired median −66 bytes), with two high candidate snapshots. In temporary
archived copies, `size_of` of the TCP
`Core` and return `Desk` was 328 and 40 bytes on both revisions;
`size_of_val` of `run_staged` with a boxed empty-reply handler was 1,520 on
both. Idle buffer release and handler lifetime rules are unchanged. The
layout check is exact for this monomorphization; the live counts are noisy
snapshots that include the runtime.
