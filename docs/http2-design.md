# A native HTTP/2 server after the task core

Proposal for stable support after the [stage 2 replacement](task-core.md#goals-for-stages-1-and-2).
The [one-server prototype](one-server.md) exposes the native driver only under an unstable feature.
For applications use hyper through `ritsu-compat` ([decision 0119](decisions.md));
keep it as the fallback and for clients. No scheduler changes, new unsafe or production
HTTP dependencies. Numbers below are starting budgets, not measurements.

## The unit a handler owns is one request

Today [Exchange<S>](../crates/ritsu-http/src/server.rs) takes a boxed HTTP/1
core, including the transport, and returns it through `Desk` on drop. Waiting for
that return before dispatching another request is correct only on HTTP/1.
Keep `serve`, `serve_with`, `ServerConnection<S>` and typed `upgrade` intact.
Add `serve_requests` with a protocol selector and `Fn(RequestExchange<S>) -> F`
where the function is Send + Sync and F is a Send future returning `Result<(), Error>`;
both are 'static. One function can now be called concurrently on the same connection.

```rust
use ritsu::io::{PollRead, PollWrite};
use ritsu_http::{Error, requests::RequestExchange, Response, proto::Status};

async fn handle<S: PollRead + PollWrite>(mut x: RequestExchange<S>) -> Result<(), Error> {
    if x.request().path() != "/echo" {
        return x.respond(Response::new(Status::NOT_FOUND)).await;
    }
    x.limit_body(8192);
    let bytes = x.read_to_end(8192).await?;
    x.respond(Response::new(Status::OK).body(bytes)).await
}
```

- `RequestExchange<S>` keeps the transport type while hiding the wire variant.
  The H1 arm adapts PollRead + PollWrite into AsyncRead + AsyncWrite and uses
  the existing exchange. Keep the direct H1 path for comparison. The facade
  cannot close the connection or take a raw socket except through an H1
  WebSocket upgrade. H3 would supply its own QUIC credit and QPACK.
- `request()` returns a view with method, raw target, path/query, scheme,
  authority, `Headers`, optional declared length and a non-exhaustive protocol
  tag. Do not extend the exhaustive H1 `Version` or invent `Framing::Chunked`.
  Derive authority from absolute target or Host on H1; use :authority on H2,
  falling back to Host. Reject conflicts. Preserve repeated fields, join split
  Cookie values with `; `, keep paths undecoded and redact as in decisions 0088/0100.
- Keep `peer`, `shutdown_token`, `limit_body`, `read`, `read_to_end`, `trailers`,
  `respond`, `start`, `write`, `finish` and `finish_with_trailers`. Validate the
  response before committing; suppress HEAD data, enforce declared lengths.
  First read handles Expect: 100-continue. An over-limit read fails before
  delivery of excess bytes; send 413 if still possible. An early final response
  drains within H1 limits or closes; on H2 flush END_STREAM before cancelling
  the unread side with RST_STREAM(NO_ERROR), not before the reply.
- Dropping a pending read consumes nothing; cancelling `read_to_end` loses the
  prefix already returned by reads. A cancelled write poisons the exchange;
  never replay a possible prefix. Close H1, reset only that stream on H2.
  Explicitly finish a started response; missing response gives 500.
  Error/panic after commit can truncate it. Keep the endpoint live if handed
  off, but bound it by the scope deadline. Reset wakes both halves with error
  and requests child cancellation; a racing success cannot reopen the stream.

## Two layers, one owner of wire order

**`ritsu-http-proto::h2`** is a deterministic machine. No socket, clock reads,
wakers or tasks. Feed a byte slice and get consumed length and a bounded batch
of events, or NeedInput/NeedOutput/error. Other inputs: elapsed ticks, admission
result, application commands, bytes consumed, transport progress, EOF and stop.
Outputs: validated heads, body ranges, trailers, cancellations, bytes to write,
next deadline. Stop before consuming input that needs a full output slot.
Replay the same inputs in simulation. Use plain Rust functions with contracts.

1. Check the 24-byte preface and first non-ACK SETTINGS, emit server SETTINGS
   first. Incrementally read the nine-byte header, check length before allocation,
   stream zero rules, fixed sizes, flags and padding. Skip unknown types by
   length except inside a field block. No resynchronization after connection error.
2. One HPACK decoder per connection, in wire order, including refused heads.
   Decode indexed and literal forms, size updates only at block start, checked
   prefix integers, static and evicting dynamic tables, Huffman EOS and final
   padding per [RFC 7541](https://www.rfc-editor.org/rfc/rfc7541). Start the
   encoder with static references and raw literals only, never-index sensitive
   fields. No mutable encoder table to roll back on reset. Serialize HEADERS
   through END_HEADERS without interleaving, even across short writes.
3. Validate before constructing shared Method/Headers types: lowercase names,
   legal values, required unique pseudo-fields first, none in trailers, no
   connection fields or transfer-encoding, TE only `trailers`. Check content-length
   against unpadded DATA at END_STREAM. Trailers must end the stream. Malformed
   HTTP is stream PROTOCOL_ERROR; broken HPACK is connection COMPRESSION_ERROR.
   A valid classic CONNECT gets 501; no extended CONNECT or server push.
4. Track highest client ID and a bounded map: odd increasing opens, skipped IDs
   closed, open → either half closed → closed, reset from either side. No per-ID
   history: minimally process late frames on closed streams (§5.1), updating HPACK
   and connection credit without dispatch. Key commands by connection and wire ID,
   never a recycled slot. Separate highest possibly dispatched ID for GOAWAY.
5. Apply peer SETTINGS in order before ACK. Track local SETTINGS until ACK;
   allow for frames in flight under old settings. Use signed wide arithmetic
   for initial-window deltas on active send streams; a negative result stalls
   DATA, not control. Check 31-bit overflow and zero increments at the right
   scope (§6.9); overflow from a SETTINGS change is a connection error.

**`ritsu-http`** selects H1 or H2 by TLS ALPN (`h2`) or explicit cleartext
prior knowledge, never h2c Upgrade or fallback after a bad preface. One movable
connection task owns both directions of the poll transport, TLS, machine and
write cursor. Splitting reads and writes would require coordinating SETTINGS,
resets and two windows on the hottest path. One scoped Send child per admitted
request keeps user polls out of that task and lets idle workers steal them.
Compare [hyper's dispatch](https://github.com/hyperium/hyper/blob/d08c097f4f2a386ac2893c9b8c1119b190d332ba/src/proto/h2/server.rs)
and [h2's shared stream state](https://github.com/hyperium/h2/blob/39a3c7c3fc511db2a402f9c93a4b1877c3cf8933/src/proto/streams/streams.rs).

- Reserve task and byte permits before constructing work. Never wait for a
  child slot in the driver. REFUSED_STREAM only before any application effect.
  Keep handles until joined, reap individually. Charges follow the scope, not
  a worker. Use ordinary worker FIFOs and coalesced wakes, no affinity setting.
- Cross tasks in batches, not frames. Pack incoming DATA into charged 16 KiB
  pages per stream; publish even a partial page at turn end. Refill the tail
  rather than allocating a page for each tiny delivery. Swap ready lists
  and consumed counts under a short mailbox mutex once per batch. One ready
  entry per stream; reserve independent flags for cancellation and credit even
  when data slots are full. Register then recheck; publish before waking. Never
  poll, wake or destroy user values under a guard. Only the driver touches windows.
- Rotate reads, commands, timers, joins and writes each poll. Try each even if
  another is pending. Yield with a recorded wake after 64 frames or 256 KiB of
  work, whichever comes first; otherwise arm the relevant sources. Bound HPACK
  work per turn too. Process buffered resets before launching that batch's children.
  A blocked writer must not prevent reading WINDOW_UPDATE or a deadline firing.
- Receive credit starts at 65,535 per stream, raise the connection from 65,535
  to 1 MiB by WINDOW_UPDATE. Reserve before retaining DATA or end the
  connection under [memory pressure](http2-api.md#connection-memory). Debit full DATA
  payload including padding. Return padding immediately and body bytes only
  on consumption/discard, connection only after stream close. Coalesce at half
  window or turn end when low; flush smaller releases before stalling. Never
  wait on a full stream mailbox: its outstanding credit already has storage.
- Send urgent ACKs first, then round-robin writable streams, one ≤16 KiB DATA
  each. Alternate control and stream batches under sustained load.
  Commit only up to both positive windows and peer frame limit; charge once at
  irrevocable output selection. Empty END_STREAM needs no credit. Retain the
  exact suffix on short writes; finish any started frame or close. Discard
  uncommitted reset output. Flush once per turn with sequence receipts: a
  promised flush completes only when the transport covers it, not on enqueue.
- Stop admission on shutdown. Send GOAWAY(NO_ERROR) with last possibly handled
  ID, never increasing it. Continue minimal processing above that cut, drain
  admitted streams within ServeConfig grace (30 s), then abort, close and reap
  within cleanup (5 s). Report stuck children, never claim to preempt a poll.
  After any GOAWAY close as soon as the last stream is gone.

## Frame codec (step 3)

`ritsu_http_proto::h2::frame::Codec` starts with server SETTINGS in `pending()`.
Pass only reported write progress to `advance`. A busy output slot cannot be
replaced. Commit one frame with `send`; after HEADERS without END_HEADERS
only CONTINUATION on the same stream can follow, in either direction.
`advertise` allows one local change to the receive frame ceiling at a time.
Start its ACK timer after the last byte is written. A smaller ceiling takes
full effect on the ACK, not at commitment.

Call `receive` with room for one event and keep the suffix after its count.
On a connection error close; on `Payload::StreamError` the next boundary is
known. A frame borrows the reusable input buffer. Account for each event
before reading again, including `Skipped` and ACKs. Replay `Changes::entries`
from `before`, checking active windows at each step, before committing the
empty SETTINGS ACK. Only the peer snapshot and number of owed receipts are
kept by the codec. Step 5 owns that replay, rate limits, idle priority IDs,
flow control, retained-capacity accounting and timers.

[Verus](../crates/ritsu-http-proto/proofs/h2_frame.rs) checks the production
byte functions for magic (including the first mismatch), 24-bit lengths,
padding bounds, exact gathered and skipped prefixes, and short writes. The
split lemmas compare consumed counts, bytes and untouched tails, including
the two gathers around a checked header. They do not verify the dispatch
code, frame semantics, settings or allocation. Test those with `cargo test
-p ritsu-http-proto --lib h2::frame` and `scripts/fuzz.sh 30 h2_frame`.

## Stream transitions (step 5)

Use `h2::streams::Streams` beside `Codec`. Supply a unique connection epoch,
advance `tick` in monotone milliseconds before events and on deadlines, and
call `receive` for every codec event. Drain simultaneous cancellations with
repeated ticks. Start the settings deadline on a complete write. Report socket
demand and progress with `written`, including transitions to or from idle.
Connection errors are terminal; a reset action tells the owner to discard
queued bytes, cancel the child and send RST_STREAM. Release task permits at
join, **not** on removal from this table. Never reuse a connection epoch
while a command can still arrive. No push means neither reserved state is
reachable. Skipped IDs and all retired IDs receive §5.1 minimal processing.

### Skipped IDs

[RFC 9113 §5.1.1](https://www.rfc-editor.org/rfc/rfc9113#section-5.1.1)
requires increasing new IDs and a connection PROTOCOL_ERROR for an unexpected
identifier. But opening 5 immediately closes idle 3. We interpret HEADERS on
3 as a frame on a known closed stream, not an idle-to-open transition:
[§5.1](https://www.rfc-editor.org/rfc/rfc9113#section-5.1) explicitly permits
minimal processing for *all* closed streams. Decode for HPACK, never dispatch
3. Even IDs remain unexpected. Rejecting every absent lower ID would also
reject trailers in flight after a local reset, where discard is mandatory.

[h2spec v2.6.0](https://github.com/summerwind/h2spec/blob/v2.6.0/http2/5_1_1_stream_identifiers.go)
expects the stricter reading. `skipped_id_is_closed_not_a_second_request`
sends the preface, empty SETTINGS and two END_HEADERS|END_STREAM HEADERS
(5 then 3, each `82 86 84 01 01 78`). [h2 0.4.21](https://github.com/hyperium/h2/blob/v0.4.21/src/proto/streams/recv.rs#L134-L148)
and [Go 1.27.3](https://github.com/golang/go/blob/go1.27.3/src/net/http/internal/http2/server.go#L1901)
returned GOAWAY(5, PROTOCOL_ERROR) on those bytes (Go tested separately with
`net/http` unencrypted HTTP/2 on loopback). Ritsu replies only on 5, then
GOAWAY(5, NO_ERROR) on test shutdown. Keep `http2/5.1.1/2` on the exact
exception list; this is a deliberate difference, not peer agreement.

### h2spec differences

**Whose differences these are.** All of them are Ritsu's own driver's. h2spec
runs only against it, through the private test listener and through
`serve_requests`; Hyper's server is not under this gate. The columns for h2 and
Go are a comparison, not a run.

**Why four cases need a live stream.** The [v2.6.0 case](https://github.com/summerwind/h2spec/blob/v2.6.0/http2/6_3_priority.go)
sends GET with END_STREAM, then writes the PRIORITY frame header and
its four-byte payload separately. `VerifyStreamError` keeps reading past DATA. On timeout
it reports the last ordinary frame, not necessarily the first reply.
The handler can legally finish `hello` before the bad frame is complete.
With both ends closed, `Streams::close` removes the ID; `streams/input.rs`
then does minimal processing (RFC 9113 §5.1), not a reset on a closed stream.
On a live stream the same length error requires FRAME_SIZE_ERROR (§6.3).

The [6.1/2 case](https://github.com/summerwind/h2spec/blob/v2.6.0/http2/6_1_data.go)
has the same shape with DATA after END_STREAM: where the reply won, the late
DATA only returns its connection credit, as in 5.1/11. It failed so once in CI,
against `serve_requests`. 5.1/5 is the same case as 6.1/2 under another number
and failed so in the next run; 5.1/6 sends HEADERS in that place.

Only final five-byte DATA on stream 1, and for the DATA cases also the connection
WINDOW_UPDATE, can take the race path. Every run also repeats each request with
initial stream window zero, waits for response HEADERS, then sends the same bad
frame. The gate requires RST_STREAM on stream 1 with code 6 for PRIORITY and 5
for DATA and HEADERS. A timeout, disconnect, DATA or another error fails this replay. It
tests the live branch, not the timing of the original CI run, for which there is
no frame trace.

**Why 5.1/6 needs the same hold.** In [full Checks](https://github.com/mkusaka/ritsu/actions/runs/53279197853),
the second HEADERS could arrive after the five-byte reply retired the stream.
For that case only the exact final DATA observation takes the race path. Every
run still requires `RST_STREAM(1, STREAM_CLOSED)` with the first request's data
credit held at zero and after its response HEADERS, through both server entries.
A timeout, another reset code, or DATA fails this live-stream check.

Keep these seven exceptions in [the gate](../scripts/h2spec.py). The numbers
are [v2.6.0 HTTP/2 cases](https://github.com/summerwind/h2spec/tree/v2.6.0/http2),
not RFC 9113 section numbers. In the table, S means a stream error, C a
connection error, SC is STREAM_CLOSED and P is PROTOCOL_ERROR. The tool's
[verifier](https://github.com/summerwind/h2spec/blob/v2.6.0/spec/verifier.go)
also accepts a matching GOAWAY for S and a closed connection for either.
The last column is a source comparison of both servers, not a wire capture.

| Case | Input and expected error | Ritsu | h2 and Go |
| --- | --- | --- | --- |
| 5.1/8 | Open 1, CANCEL it, then final DATA `test`: S/SC | Return four bytes of connection credit | S/SC |
| 5.1/9 | Same reset, then final request HEADERS on 1: S/SC | Decode and discard | C/P |
| 5.1/11 | Wait for both END_STREAMs, then final DATA `test`: S/SC | Return four bytes of connection credit | S/SC |
| 5.1/12 | Same close, repeat the final request HEADERS: C/SC | Decode and discard | C/P |
| 5.1.1/2 | Final request HEADERS on 5 then 3: C/P | Serve only 5; [why 3 is closed](#skipped-ids) | C/P |
| 5.3.1/1 | Final HEADERS on 1 depend on 1: S/P | Serve 1 | S/P |
| 5.3.1/2 | PRIORITY on idle 1 depends on 1: S/P | Leave 1 idle | S/P |

**Closed streams.** [RFC 9113 §6.1](https://www.rfc-editor.org/rfc/rfc9113#section-6.1)
requires S/SC for DATA outside open or half-closed (local). We read the
explicit [§5.1 closed-state rule](https://www.rfc-editor.org/rfc/rfc9113#section-5.1)
as an exception: minimal processing is mandatory for frames in flight after
our reset and expressly allowed for *all* closed streams. Otherwise even
mandatory discard would be impossible. After a peer reset §6.4 also forbids
sending anything on that stream except PRIORITY. After both ends finish,
§5.1 allows a connection error but does not require one. Distinguishing
these histories forever would defeat bounded retirement. This exception does
not cover half-closed (remote): `Streams::data` and `head` still reset it.

`retired_frames_preserve_connection_state_without_delivery` checks both
closures. `data` charges the entire payload (§§5.2, 6.1), retaining nothing.
`process` rate-limits discarded heads and decodes before `head` checks the ID
(§4.3: even discarded blocks affect compression; decoding errors remain fatal).
The next request uses a dynamic entry inserted only by the late block
([RFC 7541 §§2.2, 6.2.1](https://www.rfc-editor.org/rfc/rfc7541#section-6.2.1)).
No second HTTP message reaches application semantics.

**Self-dependency.** [RFC 7540 §5.3.1](https://www.rfc-editor.org/rfc/rfc7540#section-5.3.1)
required S/P. [RFC 9113 §5.3.2](https://www.rfc-editor.org/rfc/rfc9113#section-5.3.2)
deprecates that scheme; §§6.2–6.3 retain the wire layout, not the cycle
rule (see also RFC 9218 §2). `frame` consumes the five bytes, validates
framing and stream IDs, and `process` charges the priority budget. There is
no tree to cycle. Rejecting HEADERS would require carrying a dependency error
through HPACK and any CONTINUATIONs; resetting idle 1 for standalone PRIORITY
would itself violate §5.1. `legacy_self_dependencies_do_not_change_stream_state`
passes both encodings through the codec and opens 1 exactly once.

**Reference paths.** For retired IDs (not pending writes or local resets),
[h2 0.4.21](https://github.com/hyperium/h2/tree/v0.4.21/src) unlinks closed
streams in `proto/streams/counts.rs::transition_after`. In `streams.rs`,
`recv_data` accounts forgotten DATA then requests a reset; server
`recv_headers` goes through `recv.rs::open`, which rejects IDs below the
next ID. `codec/framed_read.rs` maps both `InvalidDependencyId` cases to
stream errors. [Go 1.27.3](https://github.com/golang/go/blob/go1.27.3/src/net/http/internal/http2/server.go)
returns connection credit then a stream error in `processData`, rejects
absent IDs at or below `maxClientStreamID` in `processHeaders`, and calls
`checkPriority` from both `processHeaders` and `processPriority`.

### Field blocks and stream accounting

`receive` decodes the complete field block with one HPACK decoder even after
`stop` or refusal. It returns `(action, fields)`; only Open and Trailers carry
fields. A valid classic CONNECT gives NotImplemented: send 501 and do not
dispatch a tunnel. This origin-server profile requires an authority or Host,
compares both case-insensitively without normalizing ports, and accepts only
origin paths or OPTIONS `*`. Repeated lengths must agree, as in H1. Check
length on unpadded content, including an end on headers or trailers. Trailers
refuse the same names as H1. Field errors are stream errors, not a reason to
stop HPACK halfway. `admit` is the external resource decision at
END_HEADERS. Reserve a control slot before reading and commit actions in order.
Use `consume` with cumulative body offsets, not deltas. Padding and discarded
bytes become pending immediately. `grant` moves pending credit into the wire
window only at output selection. On terminal closure discard unread content
and return connection credit only. The experimental driver keeps the 1 MiB
window but charges each page before allocation. If a charge fails, discard
that delivery and reset the stream. CANCEL ([RFC 9113 §7](https://www.rfc-editor.org/rfc/rfc9113#section-7))
means the stream is no longer needed; REFUSED_STREAM would wrongly promise
that processing never started. Charge the discard and later DATA on the
retired ID to the tiny-frame budget. The reset also needs a local reset token
(64/s) and one of 128 control slots. Exhausting any limit is a connection
error. This does not reduce windows retroactively.

Outgoing DATA is unpadded. Call `queue` before
enqueueing, `writable` to plan, `commit` exactly once at irrevocable selection
(including empty END_STREAM), never on short writes. Response field order,
retained storage, tasks, preface/partial-frame and idle timers belong to the
driver. The rate test (30 s and 240 B/s by default) uses the average since continuous demand began.
A piece queued at the instant of the last commit continues that demand.

On arm64 `size_of` reports 376 bytes for Streams and 112 per live entry.
The flat map reserves 100 entries on first use, the idle list up to 400 bytes,
and one reusable encoded block up to 65,536 bytes: 77,512 bytes including
the inline object, excluding allocator rounding, codec (208 inline plus its
two buffers), HPACK heap storage, decoded fields, endpoints and queued payloads. Check actual capacities
at integration. Run `cargo test -p ritsu-http-proto --lib h2::streams` for
bounded generated histories, rate boundaries, ordered settings and late frames.
[Verus](../crates/ritsu-http-proto/proofs/h2_streams.rs) checks the production
stream table, commands and frame dispatcher. The [stream proof](http2-proof.md)
links retirement, credit and window accounting, GOAWAY cuts and frame costs to
those calls. `scripts/streams-control.sh` rejects 38 production mutations and five
false claims. The codec and field contracts, monotone clock and owner discipline
remain boundaries.
The [instrumented frame split comparison](https://github.com/mkusaka/ritsu/actions/runs/52475036502)
completed 20,173,136 executions in 1,201 seconds, adding 1,347 corpus units.
This checks split equivalence, not RFC conformance or a coverage percentage.

## Proposed defaults and boundary tests

Use [RFC 9113 §§4–8,10](https://www.rfc-editor.org/rfc/rfc9113) for wire errors.
Policy excess below closes with best-effort GOAWAY(ENHANCE_YOUR_CALM) unless
specified; never wait for room to signal it. Per-connection token buckets start
full, refill continuously at capacity per second, debit before expensive work.
Test exactly at the limit, one beyond, and refill with a virtual clock.

| Pressure | Counter and default | Test and required observation |
| --- | --- | --- |
| Rapid reset | Advertise 100 concurrent streams; 64 peer resets/s and separately 64 locally generated error resets/s, independent of live count | Alternate open/reset with one live stream, also reset after dispatch. Stop at 65, no orphan or permit refund before cleanup |
| CONTINUATION flood | Per block 16 continuations including empty, 64 KiB encoded, absolute 10 s from first header, including rejected streams | Empty 17th, byte trickle and oversized final fragment close; interleaved PING is PROTOCOL_ERROR |
| HPACK expansion | 4096-byte dynamic table; 100 fields, 8 KiB per name+value, 64 KiB decoded head, 8 KiB trailers, count name+value+32 per occurrence; 10 octets per integer | Repeat one large indexed field, overflow a length, split Huffman padding. Bound before copy; close on budget rather than skip compressed bytes and reuse context |
| PING | One request after nonempty response DATA uses the shared tiny budget; otherwise 16/s including ACKs; no reply to ACK | Echo 8 bytes once per request, then flood ACKs; output stays bounded |
| SETTINGS | 8 frames/s including ACKs, 32 entries/frame including repeats, 10 s for our ACK | Toggle initial window, send unknown duplicates and withhold ACK. Check ordered changes, one ACK per non-ACK, SETTINGS_TIMEOUT |
| Tiny control bursts | 4096 empty non-final DATA, storage failures, any DATA on closed streams, GOAWAY, unknown frames or sub-256-byte window grants/s combined | Flood one-byte grants beside a large download. Bound turns and close on excess without building a queue of DATA frames |
| Slow windows or TCP | 64 KiB queued response/stream, 1 MiB total, 128 pending control frames. 30 s without write progress or below 240 B/s after 30 s grace | Freeze one stream then trickle single-byte grants; sibling finishes, stalled stream cancels. Freeze connection credit or socket: close within bound |
| Dependency trees | Zero dependency nodes. 256 priority frames/s, counting each field block for a closed stream or after `stop` as one; at most 100 active plus idle prioritized IDs combined | Reparent idle IDs, repeat updates, open a previously idle ID. No tree walk; 101st distinct combined ID via update gives PROTOCOL_ERROR |

Send SETTINGS_NO_RFC7540_PRIORITIES=1 in the first SETTINGS, validate its value
and reject changes. Ignore legacy weights after frame validation. Validate
PRIORITY_UPDATE on stream zero, reject zero and idle push targets, retain only
idle request IDs for [RFC 9218 §§2.1,7.1](https://www.rfc-editor.org/rfc/rfc9218#section-7.1)
accounting. Drop skipped IDs. No scheduling preference from untrusted hints.

Keep H1's 1 MiB default request content limit, 30 s body stall and rate rule,
60 s idle without requests, 10 s preface/partial frame and 1024 connections.
The first three and the write limits follow `ServerConfig`. The reader enforces
the content limit; the stream machine only counts up to 4 GiB.
Add 5 min absolute stream lifetime and 128 tasks per connection including
children. Charge actual retained capacities, not slice lengths, against 16 MiB
protocol storage per connection and by default 512 MiB per server, with control
and decode reserves first. Charge partially filled pages at full capacity;
if a head cannot be retained, finish bounded decoding and refuse before dispatch.
Refuse new work under pressure, never revoke advertised credit.
These are ceilings, not eager allocations or bounds on application heap, TLS or
kernel memory. Test reconnect churn at server saturation and a healthy peer
beside empty-frame floods; count turns, peak charges and releases after close.

## Client replays

[`h2_clients`](../crates/ritsu-http-proto/tests/h2_clients.rs) feeds the public
stream machine, not a network driver. The sources below establish event shapes.
Burst sizes, timing and window deltas are test inputs, not observed frequencies.

- **Drain.** Chromium 131.0.6778.85 can add a
  [Priority field](https://github.com/chromium/chromium/blob/131.0.6778.85/net/spdy/spdy_http_utils.cc#L227-L240).
  It is not the [legacy dependency flag](https://github.com/chromium/chromium/blob/131.0.6778.85/net/spdy/spdy_session.cc#L1039-L1077).
  After `stop`, 100 such heads plus one PRIORITY_UPDATE each cost 200 of 256
  tokens. The last admitted response completes. Sending both on every request
  was not confirmed. Do not infer a fresh budget at GOAWAY.
- **Before SETTINGS.** [Chromium](https://github.com/chromium/chromium/blob/131.0.6778.85/net/spdy/spdy_session.h#L79-L81),
  [Go x/net v0.33.0](https://github.com/golang/net/blob/v0.33.0/http2/transport.go#L52-L55)
  and [hyper 1.13.1](https://github.com/hyperium/hyper/blob/v1.13.1/src/proto/h2/client.rs#L61-L109)
  start at 100. [h2 0.4.21 alone](https://github.com/hyperium/h2/blob/v0.4.21/src/client.rs#L667)
  starts at `usize::MAX`; that does not establish a 165-request burst. Without
  driver action, 100 open and 64 refusals exhaust the local reset budget.
- **Download credit.** [curl 8.11.1](https://github.com/curl/curl/blob/curl-8_11_1/lib/http2.c#L278-L309)
  can submit a stream window delta through nghttp2. A one-byte delta is a
  boundary case, not a claimed default. [gRPC-Go v1.67.1](https://github.com/grpc/grpc-go/blob/v1.67.1/internal/transport/http2_client.go#L1141-L1195)
  can grow the connection window then change INITIAL_WINDOW_SIZE. The replay
  isolates those events: only the second unblocks a stream short of credit.
- **BDP probes.** With dynamic windows, [gRPC-Go v1.75.0](https://github.com/grpc/grpc-go/blob/v1.75.0/internal/transport/http2_client.go#L1169-L1202)
  starts a sample on the first DATA (even empty), returns outstanding connection
  credit before PING `02 04 10 10 09 0e 07 07`, and adds subsequent DATA lengths
  until the matching ACK. No minimum interval. The [estimator](https://github.com/grpc/grpc-go/blob/v1.75.0/internal/transport/bdp_estimator.go)
  starts at 65,535 bytes. At ≥0.66 times the estimate and a tied or new peak
  bandwidth (sample / 1.5 smoothed RTTs), grow to twice the sample, capped at
  16 MiB. Growth sends connection credit and INITIAL_WINDOW_SIZE; sampling
  stops at the cap. [Normal credit](https://github.com/grpc/grpc-go/blob/v1.75.0/internal/transport/flowcontrol.go)
  returns at a quarter window, on receipt for the connection and read for the stream.

  Replay 100-byte responses in chunks on one stream, read each chunk and return
  each ACK before the next DATA. No growth; stream grants are 16,400 bytes.
  At 10 ms spacing the old 16/s bucket closed on probe 19 (16 + 2.88 tokens).
  Now committing nonempty DATA sets one bit. The next non-ACK PING clears it
  and pays the shared 4096/s tiny-control bucket instead. No accumulation,
  payload match or trust in peer grants. At 1, 10 and 63 ms, 2,049 pairs pass.
  At 1 ms this spends 2,000/s, leaving 2,096/s. With no refill, 2,048 pairs
  fit and the next 100-byte grant closes: a sufficiently fast correct client
  can still hit the limit. Without DATA, request 17 still closes even with
  matching grants; ACKs always cost a regular token. Even with continuous
  DATA, at most 4,096 extra probes/s (one second of burst) and 128 outstanding
  controls. These are synthetic schedules, not throughput measurements.
- **Upload end.** [Go](https://github.com/golang/net/blob/v0.33.0/http2/transport.go#L2015-L2023)
  and [hyper](https://github.com/hyperium/hyper/blob/v1.13.1/src/proto/h2/mod.rs#L283-L289)
  can end with empty DATA. It delivers one end and permits the reply.
- **Cancellation.** Firefox 133.0 [closes a transaction with CANCEL](https://github.com/mozilla-firefox/firefox/blob/FIREFOX_133_0_RELEASE/netwerk/protocol/http/Http2Session.cpp#L3911-L3934)
  and [conditionally emits a reset](https://github.com/mozilla-firefox/firefox/blob/FIREFOX_133_0_RELEASE/netwerk/protocol/http/Http2Session.cpp#L1325-L1337).
  A navigation cancelling 65 live requests without refill was not confirmed.
  The first 64 cancel only their streams; the 65th closes the connection.

## Driver acceptance tests

The state machine cannot enforce these alone. They come from the
[audit of known attacks](security-protocols.md). Each needs a test before HTTP/2
is enabled. The [design review](security-design.md#http2-server) lists what else to settle.

| Test | Attack | Required result |
| --- | --- | --- |
| D1 | Open and reset, or provoke a reset, while handlers ignore cancellation | The handler is cancelled, and its task permit returns only after it has ended. Never more than 128 tasks |
| D2 | Requests and their resets arrive in one read | Buffered resets are handled before handlers start |
| D3 | 100 streams, zero window | Their fields and output count toward the 16 MiB of the connection and the 512 MiB of the server until released. New streams are refused at the limit |
| D4 | PING, SETTINGS and resets while the client does not read | A control slot is reserved before each read. At most 128 wait, then the connection closes |
| D5 | The socket accepts nothing or one byte at a time | Reads, `tick` and the deadlines go on. Progress is reported only for bytes written |
| D6 | Reset of a stream with queued output | The output is dropped at once and its capacity returned |
| D7 | More bytes after a connection error | Nothing more reaches codec or streams. One GOAWAY is tried and the output ends. More input is discarded until the peer closes, for at most `drain_timeout`, because closing with unread input resets the connection and can destroy the GOAWAY |
| D8 | Partial preface, partial frame, or no streams | Closed after 10 s, 10 s and 60 s. The first two end with ENHANCE_YOUR_CALM (or SETTINGS_TIMEOUT), the last with NO_ERROR and not as a failure |
| D9 | One read full of tiny frames or field blocks | At most 64 frames or 256 KiB per turn. Other connections of the worker go on |
| D10 | Preface without ALPN `h2`, `Upgrade: h2c`, or HTTP/1.1 bytes after ALPN `h2` | No switch and no fallback. Cleartext needs an explicit setting |
| D11 | A handler answers with connection fields, line breaks or forbidden trailers | Refused as in HTTP/1.1. Request trailers stay apart from the headers |
| D12 | A complete response before the end of the upload, 65 times in a second | RST_STREAM(NO_ERROR) does not count as an error of the peer |
| D13 | 165 optimistic requests before the peer ACKs our first SETTINGS | On the first capacity refusal before ACK, call `stop` before the next frame and send GOAWAY with the returned cut. Finish the 100 admitted requests. Keep decoding later heads under the discard budget, not one reset per request |
| D14 | A handler holds 65,535 upload bytes and the stream has no credit | Report consumption promptly, reserve output and flush both grants without waiting for more input. Bound handler waits separately. A stall while we withhold credit is local backpressure, not evidence of a slow peer. Keep ticking: at `body_timeout` (30 s) the machine cancels even this stream; do not extend the 5 min lifetime |
| D15 | Request heads of many open streams, each within the head limits | The open heads of one connection keep at most 1 MiB beyond 32 KiB a stream. A stream past it gets REFUSED_STREAM, also before the SETTINGS ACK; the connection goes on, within the 64 local resets a second |

### Loopback acceptance

`cargo +stable test -p ritsu-compat --features hyper --test h2_driver`
passed on macOS arm64 (27 passed, one ignored listener for h2spec). The
[test fixture](../crates/ritsu-compat/tests/native/network.rs) runs 15 cases
on both loopback TCP and ritsu-tls with ALPN `h2`, plus two TLS-only cases.
It drives the private driver with a simulated clock on Linux and macOS. The
30 s wall timeout guards each case; it is not a performance assertion.
For D4 and D5 the fixture holds writes and flushes pending after the first
stall. A small socket buffer alone can drain while the peer sends more input.
Reads still go through TCP or TLS.

| Cases | Observed result |
| --- | --- |
| D3, D6: zero window | 100 heads of 10 KiB and 100 queued 8 KiB chunks fit the 16 MiB connection and 1 MiB output budgets. Reset returns one chunk immediately |
| D4, D5: non-reader | With small socket buffers and credit for a 1 MiB response, pending output does not prevent processing PING, SETTINGS and invalid requests. Close at 128 waiting controls or 30 s without progress |
| D7: fatal DATA followed by 45,000 bytes | One protocol-error GOAWAY, no answers to the suffix, clean output end. Drain until peer close or the configured limit, including with an open upload (0212) |
| D8: partial preface, partial PING, unfinished field block, idle | Still open one tick before the deadline; error at 10 s, clean end at 60 s idle. For the preface, SETTINGS timeout wins the tie |
| D9: tiny frames | At most 32 input frames per turn; 4,096 unknown frames accepted, the next closes |
| D10: wrong protocol | No HTTP/1.1 fallback or h2c upgrade. With no ALPN the fixture closes without starting the driver |
| Open upload | Half-close (early close_notify on TLS), abortive TCP close and TLS EOF without close_notify cancel. After local GOAWAY at 1, stream 1 can finish but 3 gets no reply; grace expiry cancels instead |

Every driver run checks zero unjoined tasks and zero remaining server charges.
These are protocol counters, not process memory or kernel buffer sizes. Exact
read boundaries, single-byte writes, simultaneous server-budget exhaustion and
handler schedules remain simulated. The fixture does not enable a server or
establish a production ALPN or clock policy.

## HPACK implementation boundary

[The codec](../crates/ritsu-http-proto/src/h2/hpack/mod.rs) takes one complete
block. The stream machine borrows an unsplit HEADERS block and buffers only
fragmented blocks. Both go through the packed decoder in wire order, including
refused streams. The caller still has to cap fragments **before** buffering,
charge retained capacities, enforce deadlines and validate HTTP. A failed
context cannot be reused. The advertised table size stays at 4096. Store newest
first: insertion shifts at most 127 other entries, eviction pops the oldest.
Raw strings borrow input; Huffman strings share one 8192-byte scratch buffer.
Charge each field before copying it. `encode` preflights the list and emits no
dynamic references. Preserve `Field::sensitive` when forwarding.

[Verus](../crates/ritsu-http-proto/proofs/hpack.rs) checks production index
translation, maximal prefix retention on eviction, insertion and decoded list
accounting against the sum of actual field lengths plus 32, and checked integer
arithmetic and consumption. The [codec ledger](hpack-proof.md) also describes
the checked encoder/decoder round trip. The static and Huffman table contents
remain trusted; the tests check all 257 Appendix B codes at every bit offset
against the RFC bit strings, and Appendix C in order.
No claim about the HTTP/2 server follows from these checks.

## Evidence before enabling

- Follow [H1 framing](http-framing.md): prove production transitions in Verus,
  not just a parallel model. Start with split-invariant frame consumption and
  untouched suffix, checked lengths, HPACK index/eviction and expansion bounds.
  Then prove single dispatch, terminal reset, monotone GOAWAY, conservation of
  both credits including discard, and one release per charge. Negative controls:
  omit padding debit, double release, accept a stale command. Keep Huffman table
  contents, collection glue, TLS, OS delivery and terminating user polls explicit
  assumptions until checked. No end-to-end claim from these lemmas.
- Generate event histories against a small independent model. Simulate short
  I/O, EOF, deadlines, scope refusal, cancellation at every await, migration,
  panic and shutdown with queues full. Loom-check publication/reset/close races.
  Require progress for enabled siblings under fair service and writable transport.
- [Existing fuzz targets](../fuzz/fuzz_targets) `http_request`, `http_response`,
  `http_body`, `http_url` cover H1/URL, not H2. Keep them for shared regressions.
  `h2_frame` checks splits and a sentinel; `hpack` checks table reuse and round trips.
  Run `bash scripts/fuzz.sh 30 h2_connection` to compare whole and split reads
  through the codec and stream machine. The first byte counts command bytes;
  the remainder follows a fixed preface and SETTINGS. Commands modulo ten select
  a frame, consume, stream grant, connection grant, queue, write, cancel, stop,
  retire control or advance time. Remaining frames run after the commands.
  The target tracks delivered and queued bytes and outstanding controls. Codec
  errors must stick; stream errors require the owner to drop the connection.
- Run pinned h2spec HTTP/2 and HPACK suites on fresh cleartext connections,
  then TLS. Record each discrepancy against 9113: it tests older 7540 rules,
  notably priorities. No blanket exclusions. Replay identical scripted clients
  against hyper/h2 and native with matching limits and handlers. Compare decoded
  requests, trailers, response bodies, error scope and retry cut, not frame
  packing, dynamic indexes or timing. Adjudicate disagreements by RFC and add
  regressions. Test our stricter limits separately, not by weakening either arm.

## Is it worth maintaining?

Extend [receive](receive.md) with a server comparison: native/Ritsu, hyper on
Ritsu via Compat, hyper on Tokio. Same locked hyper, release compiler, CPU sets,
rustls/ALPN, payloads, flush points, fixed windows and concurrency. Also report
stock hyper separately. Drive from independent unsaturated clients; check bytes,
status and errors. Use plain and TLS, local and 20 ms RTT, 1/8/12 workers,
1/64/1000 connections, 1/32/100 streams (select feasible pairs). Include 64 B
replies, 1 MiB uploads, GiB downloads, mixed small replies beside a stalled
reader, bursts and spaced arrivals at equal offered load, then saturation.

On dedicated hosts alternate arms for seven paired rounds after warmup. Publish
raw samples, medians per host and paired 95% intervals: goodput, CPU/reply or
GiB, p50/p99/p99.9 from scheduled arrival, RSS, allocations, wire bytes, wakes,
futexes and syscalls. Count dependencies and stripped size. Recheck H1 alone.
Proposed gate: no safety, soak or shutdown failures; no >3% CPU, throughput or
p99 regression against the better hyper arm on busy 8/12-worker small and mixed
loads, nor on H1 versus unchanged H1. Require ≥10% CPU or throughput win on a
primary load **or** a demonstrated bounded-resource guarantee hyper cannot give
at parity. Inconclusive intervals mean more runs. Otherwise keep Compat; do not
buy a second stack just to move a copy or win a microbenchmark.

## Independently landable steps

Rough changed lines including tests, not generated tables. Keep native serving
opt-in; each step brings its own tests, proof boundary and decision log entries.

| Order | Deliverable | Lines |
| --- | --- | ---: |
| 1 | Baseline three-arm harness with two hyper arms working and replay corpus | 700 |
| 2 | Common request view and H1 facade, existing upgrade and cancellation tests intact | 900 |
| 3 | Pure frame codec, preface, settings, split proofs and frame fuzzing | 1,400 |
| 4 | HPACK decoder and literal encoder, vectors, budget proofs and fuzzing | 2,000 |
| 5 | Stream machine, field checks, limits, credit proofs and trace simulator | 2,500 |
| 6 | Scoped mailbox and driver on simulated transport, race and cleanup checks | 1,600 |
| 7 | Opt-in TCP/TLS server, h2spec, differential and soak runs, native benchmark arm. [Connection-age drain](http2-api.md#limits-that-applications-meet) is in the driver: GOAWAY, no admission one round trip after expiry, and an already-admitted stream finishes under its own limits | 1,200 |

## Questions for the owner

See the [one-server decisions](one-server.md#decisions-before-stabilization).
Parity is sufficient only with a demonstrated resource guarantee; the gate above still applies.
