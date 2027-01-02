# One HTTP server: unstable integration proposal

**Prototype the existing request facade, not a second HTTP/2 driver.** Keep the
stable-shaped typed HTTP/1.1 entry points as the control. Enable
`ritsu-http/unstable-h2` explicitly. One listener selects exactly one protocol
per connection and uses one handler for ordinary requests and HTTP/1.1
WebSocket upgrades. HTTP/2 extended CONNECT is not part of this trial.

## Criteria before testing

- Run the same application handler over HTTP/1.1, explicit HTTP/2 prior
  knowledge and TLS with `h2`, `http/1.1` and no negotiated ALPN. A different
  protocol or failed setup must not cause a retry as another parser.
- Alternate upload and download before upload EOF; verify exact records and
  final trailers. Keep a read or write pending when testing backpressure. Run
  the existing peer and failed-body tests through the real package when they
  already use the request facade. Keep the lower-layer replay controls.
- Stop one listener while both versions have admitted work. Verify the existing
  accept/cleanup report and that no request follows the configured count cut.
- Run the demo's normal chat tests, including early bytes and shutdown where
  covered, and check the HTTP examples with independent curl. A run without
  curl HTTP/2 support does not establish interoperability.
- No new production dependency or unsafe code, no widening existing wire limits,
  and no default change to the stable HTTP/1.1 server. Do not infer a performance
  win or an adoption verdict from these functional runs. Production migration
  still requires the [stable-server adoption gate](http2-gate.md).

The alternative is to return a streaming response from the handler, as hyper
and axum do. That is convenient for a static reply but adds a second producer
and lifecycle for an interleaved upload and download or a handoff. Another
alternative is to erase the transport, then add a new splitter for upgrades.
Instead carry the existing transport type on the exchange: users do not branch
on HTTP version, and `ritsu-ws` can use the original TCP or TLS halves. Only the
wire owner can switch protocols. The server does not take ownership of tasks
that a handler explicitly starts independently.

## Peer input and failure boundary

Use the negotiated ALPN value after TLS, or an explicit fixed cleartext
selection. Without ALPN use HTTP/1.1, not cleartext fallback or sniffing. Do not
admit HTTP/1.0 or h2c Upgrade. HTTP/1.1 uses the existing validated request
head and switch checks; the WebSocket adapter still owns its handshake,
including Origin and advertised protocols. HTTP/2 reuses the already bounded
frame, HPACK, stream and output machinery. Never interpret raw bytes from the
wrong parser or offer extended CONNECT. Reserve connection and protocol seats
before HTTP parsing; an upgraded socket keeps its connection seat until it is
closed. Protocol budgets do not cover arbitrary handler memory, detached work,
TLS internals or kernel buffers. Without a [limit for each address](fair-admission.md#a-limit-for-each-address),
one peer can still exhaust shared admission.

## The application

```rust
use ritsu::{io::TcpStream, sync::CancellationToken};
use ritsu_http::{requests::{serve_requests, Protocol, RequestExchange}, Error, Response, ServeConfig};
async fn handle(mut x: RequestExchange<TcpStream>) -> Result<(), Error> {
    x.respond(Response::text(ritsu_http::proto::Status::OK, "hello")).await
}
# async fn run(listener: ritsu::io::TcpListener, rt: &ritsu::Runtime) -> std::io::Result<()> {
serve_requests(listener, rt.spawner(), ServeConfig::default(), CancellationToken::new(),
    |tcp| async move { Ok((tcp, Protocol::Http11)) }, handle).await?;
# Ok(()) }
```

With TLS, offer `h2` then `http/1.1` and return `(tls,
Protocol::alpn(tls.alpn_protocol())?)` from setup. Check the negotiated value,
not the list offered by the client. An HTTP/2-only TLS service should check
for exactly `h2`. WebSocket routes call `ritsu_ws::http::accept_request` with
`ritsu-ws/unstable-h2`. The route can use that call without testing the version
itself; the adapter refuses HTTP/2. A successful upgrade receives the original
transport and read-ahead bytes. Keep the session in the handler and observe
`shutdown_token()`. Do not detach it and expect the listener to join it.

## One policy, wire-specific enforcement

Values are defaults for a single call to `serve_requests`. Do not translate a
byte, timeout or seat from one row into a bound on an unrelated resource.

| Limit | HTTP/1.1 | HTTP/2 | Once upgraded |
| --- | --- | --- | --- |
| Head size/count | 64 KiB wire head, 100 fields, 8 KiB per line; 8 KiB trailers, configurable `limits` | Same configurable sizes on normalized metadata, no wire delimiters. Independent fixed 64 KiB encoded/decoded caps, 100 decoded entries, 8 KiB per entry and trailer block, and frame/continuation caps | HTTP check completed before 101; WebSocket has no HTTP heads |
| Head time: `header_timeout`, 10 s | From first request byte (skipped blank lines do not renew a partial head) | Also limits a fragmented field block from its first complete frame; fixed 10 s for each partial frame, preface and SETTINGS ACK. A larger setting cannot extend those bounds | The WS handshake uses the HTTP head and write limits; then no further handshake |
| Body bytes: `max_body_bytes`, 1 MiB | Decode, count delivered body bytes, send 413 if possible | Same at the read API; independent 4 GiB − 1 wire ceiling even with no configured limit | No HTTP body. WS default is 16 MiB per frame and message, not cumulative session traffic |
| Total body wait: `body_total_timeout`, 600 s | Cumulative read time, not handler pauses; already-buffered bytes can still be read | Cumulative application-read time; an earlier cap of 300 s is wall time for the whole stream including handler and response | Neither applies. WS has a separate 300 s wait budget for an unfinished message |
| Slow request: `body_timeout` 30 s, `min_body_rate` 240 B/s with 30 s grace | Scope of a body read; rate allowance adds grace to earned time | Incomplete upload including an unread full window; grace gates an average from demand, not extra earned time; END_STREAM ends upload pacing | WS frame/message timing instead; not a sustained bytes/s limit |
| Idle: `idle_timeout`, 60 s | Wait for next request; ready first byte may win the final poll | No live stream, including initial wait; checks before reading. A control frame does not buy another idle interval | WS has its own 60 s idle timeout for incoming frames |
| Write: `write_timeout` 30 s and `min_response_rate` 240 B/s with 30 s grace | Stalled partial writes/flush or slow reads of the reply end the connection | Stalled transport/shared window may end the connection; a stall local to one stream resets that stream. Time includes pending wire demand | WS `send_timeout` defaults to 60 s per stalled wait, not a minimum response rate |
| `max_connection_age`, 1 h | Stops reuse at a response boundary after age, never kills active work | Sends GOAWAY and a PING at age; final cut on ACK or 10 s, then existing streams drain under their own limits | Does not end an upgraded session |
| `max_requests_per_connection`, unset | Close after the last admitted request if configured | Final GOAWAY at the admitted head that reaches the cap; no new stream is admitted, existing streams can finish. Classic CONNECT is handled by the protocol, not counted | Upgrade can be the last request. Messages are not requests |
| `max_connections`, 1,024 | Seat before TCP accept; shared with HTTP/2 and TLS setup | Same semaphore; runtime must also fit HTTP/2 child tasks | Same seat until the socket closes, wherever it moves; detached work that does not hold the socket is not covered |
| Concurrent streams | One application exchange per connection | 100 protocol streams and 127 child/pending admission slots; may refuse earlier on memory or runtime exhaustion | One WebSocket on its TCP or TLS connection |
| `protocol_budget`, 512 MiB shared, 16 MiB per connection | Up-front parser/transport charge (226,544 B by default); it is a reservation, not a measurement of all heap bytes | 448 KiB base plus charged field, page and output capacity; max 32 KiB queued output per stream and 1 MiB per connection | HTTP reservation ends at the switch. WS state and early bytes are outside it; there is no listener-wide WS memory ledger |

The common body time is an application-read budget, not an end-to-end request
clock. Per-version framing and multiplexed window pacing cannot be made the
same by renaming fields. Smaller `limits` apply to H2 after decompression and
validation; they do not lower the fixed codec caps. The decoded head counts
method, target, scheme, authority, and regular names and values, with Cookie
crumbs joined. The joined Cookie is one field for `header_line`, as its line is on
HTTP/1.1, so by default two crumbs that together pass 8 KiB now get 431. A
configured start-line limit counts method plus target, not
a synthetic version or separators. H1 uses its actual wire lines. Unless
`max_connections_per_peer` is set, one peer can consume all admission seats, see
[fair admission](fair-admission.md).

## Shutdown and errors

One token closes the listener and notifies both versions' handlers. HTTP/1.1
can finish the active request (or one already readable at stop), then closes
without reuse. Unread bodies can drain at most 64 KiB in 1 s before reuse.
HTTP/2 freezes admission with GOAWAY and drains admitted streams; after a final
response flush, unread DATA is discarded and RST_STREAM(NO_ERROR) ends an
open upload. Grace and cleanup default to 30 s and 5 s for the accept loop.
The abort token cuts grace short. Active upgrades may send a close via their
handler; the server does not synthesize a WebSocket close frame.

`ServeReport` counts accepted connections, retryable accept errors, failed
connections, drivers aborted by the supervisor and drivers still running
at the cleanup deadline. HTTP/2 fatal errors report `Stage::Protocol` with
`Error::Http2(code)`; an ordinary stream reset or a rejected stream is not a
failed connection. `running_handlers` names unfinished invocations by TCP
connection and H1 request sequence or H2 stream ID, independently of the
driver list. Queued tasks that never entered a handler cannot start one after
the force cut. A clean return leaves no admitted handler alive. No shutdown
can preempt a blocked poll or destroy detached work. Never retry
a cancelled write; visible bytes cannot be retracted. `serve` and
`serve_with` fill `running_handlers` and `panicked_handlers` in the same way. A completed flush is
local only, and streaming handlers must explicitly finish on both versions.

## Prior art at fixed revisions

| Reference | A mistake the interfaces make easy | Ritsu's choice |
| --- | --- | --- |
| hyper [H1 builder](https://github.com/hyperium/hyper/blob/16ac4b5f42b0933d95ae9782c635d5d4c7173afc/src/server/conn/http1.rs#L351-L406) and [H2 builder](https://github.com/hyperium/hyper/blob/16ac4b5f42b0933d95ae9782c635d5d4c7173afc/src/server/conn/http2.rs#L205-L224) | Mistake a head timeout or stream ceiling for a listener-wide resource policy; the embedder must supply connection admission, timers and keep polling graceful shutdown | Put accept limits, setup time and drain on the listener; do not ask ordinary handlers to select a protocol |
| axum [serve](https://github.com/tokio-rs/axum/blob/8762520da82cd99b78b35869069b36cfa305d4b9/axum/src/serve/mod.rs#L25-L30) and [body limit](https://github.com/tokio-rs/axum/blob/8762520da82cd99b78b35869069b36cfa305d4b9/axum-core/src/extract/default_body_limit.rs#L6-L25) | Assume an extractor's default protects raw body consumers, or look for transport policy in `serve` | Apply the same configured payload cap at either version's read method; keep a streaming reply inside the same async handler |
| Go [`net/http`](https://github.com/golang/go/blob/2aae1000ea1d4b28923b96db28acf4e3b99d6aff/src/net/http/server.go#L3084-L3182) and [`Shutdown`](https://github.com/golang/go/blob/2aae1000ea1d4b28923b96db28acf4e3b99d6aff/src/net/http/server.go#L3252-L3274) | Assume H1 permits interleaved reads and writes without `EnableFullDuplex`, or that shutdown joins a hijacked socket | No duplex switch. Count a connection until its socket closes, and explicitly exclude other escaped work |
| Deno [`serve`](https://github.com/denoland/deno/blob/7ab62a769be154c0926fe8be640d48674eb79614/ext/http/00_serve.ts#L398-L416) and [`shutdown`](https://github.com/denoland/deno/blob/7ab62a769be154c0926fe8be640d48674eb79614/ext/http/00_serve.ts#L1056-L1078) | Treat aborting the `AbortSignal` like graceful `shutdown()`, or assume an accepted upgrade is an ordinary response body | Name graceful stop and abort separately and report the driver cleanup bound; keep transfer of transport ownership explicit |

## Supervision and header-policy follow-up

The accept loop is the lifetime owner. H1 reuses the accept task's [driver
peer row](../crates/ritsu-http/src/serve.rs); H2 keeps a listener entry per
stream because a reset can retire its protocol row while the task is still
being destroyed. Seal both before cancellation and never hold the book mutex
while polling, spawning, waking or destroying a user future. A clean return
requires both the driver set and the H2 book to be empty. At the existing
bounded cleanup deadline, report the remaining handler identities; Rust cannot
preempt a poll or destructor that never returns. Explicitly independent tasks
are not registered.

HTTP/1.1 retains inline handlers and its admission order. A half-close can
be a legal end of request input, not a signal that the peer cannot receive a
response. In particular an HTTP/1.1 handler parked outside I/O cannot be
notified of arbitrary remote disappearance; observe server shutdown separately.
[Why that stays](#a-client-that-leaves-while-a-http11-handler-waits).
HTTP/2 continues observing the socket and owns cancellation of its children.
The alternative, to keep supervision in the HTTP/2 driver only, loses identity
when that driver is dropped or cannot be polled. Moving all H1 handlers into
new tasks would add admission and context switches but would not distinguish
half-close from full close.

Use configured `limits` on decoded HTTP/2 metadata before handing it to the
handler. Keep the fixed HPACK budget and wire caps, and do not stop HPACK
mid-block on a narrower operator limit: sibling streams share the table.
An oversized H2 head gets stream-local 431 (414 for the start line). An
over-limit trailer discards that stream without publishing the trailers.
`Monitor::stats().header_limit_rejections` counts reported H1 and H2 limit
failures. H1 emits the existing `Failed` event; H2 emits `HeaderRejected`
with peer, stream ID, and an error category, never field values. Exhausting an
HPACK decoder budget emits that event and then the existing connection
failure, since the decoder cannot resume on a sibling. The fixed encoded-size
and CONTINUATION caps end the connection without that event or count; they
show only as the existing connection failure.

Acceptance gates: join cooperative handlers on stop, peer departure where
observable and panic; block one poll and compare the reported identity with
the admitted request, then release it. Exercise configured header boundaries
and prove continued service on the same connection in the wire test. If
replaying existing peer cases alongside a separate healthy connection, require
exact content for 32/32 serial probes, p99 at most 500 ms, and a bounded replay
that reaches each named disposition. The model-budget replay holds the
connection clock at one instant through the existing test transport and
holds its peer acknowledgment until the complete initial server SETTINGS
has been written and flushed. The healthy neighbour's latency and the
watchdog still use real time. This is a
responsiveness smoke gate, not an adoption benchmark; record the observed
host and values separately.

### What is proved about the book

`python3 scripts/http-links.py` projects the production [handler book
bodies](../crates/ritsu-http/src/handlers.rs) into [Verus](../crates/ritsu-http/proofs/support/link_handler_book.rs).
For H1 it checks publication of the next identity, capture of the active
sequence, the report predicate and retirement of exactly the guard's row.
The controls reject leaving a stale H1 entry, clearing another connection's
entry, forgetting to capture a running handler and hiding a captured one.
H2 still checks that the sealed map refuses an insertion, and that `Drop`
removes exactly the stream key it owns.

The projection treats atomics as indivisible steps and the H2 mutex as an
exclusive reference. It does not prove Rust's memory order, destruction or
scheduler. Source cuts pin the fence, the join-key rows supplied to the seal
and report, and the declaration order that keeps the registration alive until
a user future is destroyed. The H1 guard borrows an explicitly passed row, so
polling, unwinding or dropping on another thread cannot select a different
connection. `run_staged` passes no row, including when called from a handler.
An upgrade moves the socket, not the guard: the socket's seat can outlive the
driver, and an upgraded handler still counts until it returns or is destroyed.

## A client that leaves while a HTTP/1.1 handler waits

**Not repaired: the handler is not told.** Others act on the client's FIN:

| Server | While the handler waits | Bytes of a next request already there |
| --- | --- | --- |
| Go `net/http` | [Reads one byte](https://github.com/golang/go/blob/2aae1000ea1d4b28923b96db28acf4e3b99d6aff/src/net/http/server.go#L731-L821) in the background once the body is consumed; end of stream or an error cancels the request context, and the handler runs on | Keeps the byte and stops looking; cancels nothing |
| hyper | With `half_close(false)`, the default, [reads and treats end of stream as an error](https://github.com/hyperium/hyper/blob/16ac4b5f42b0933d95ae9782c635d5d4c7173afc/src/proto/h1/conn.rs#L496-L513), which drops the connection and the service future | Buffered bytes stop the look |
| nginx | While an upstream works and `proxy_ignore_client_abort` is off, [ends the request on the event flag for a hang-up](https://github.com/nginx/nginx/blob/release-1.28.0/src/http/ngx_http_upstream.c#L1398-L1484) (`EPOLLRDHUP`, `EV_EOF`) | With that flag, ends it all the same; the `MSG_PEEK` fallback sees data and does nothing |

A readiness notice of the hang-up consumes nothing, so it would be safe for
pipelined bytes. It does not say which hang-up: a client that sent its requests
and closed only its write side sends the same FIN as one that closed the socket,
and the first is owed its replies, which Ritsu sends today
(`a_half_closed_client_gets_the_replies_its_handlers_owe`). Dropping the handler
would break it. Only cancelling a token, as Go does, breaks nothing, but it is a
new API, and the runtime, which records a hang-up to shape the next read, offers
no way to wait for one without a read, which the exchange owns. A reset is unambiguous, but an orderly close sends none before the server
writes. A handler that waits for an event should bound the wait, or write
something while waiting: a write to a closed peer soon fails.

## Cost of the handler book for plain `serve`

The original supervision under stable `serve` lent the listener's handler
book to the thread on each poll and entered and left it on each request.
The [paired request-cost
screen](http2-measure.md#request-cost-screens-one-method-for-http11-and-http2)
times that with its `serve` fixture: `a2181120` against `bbcf284b`, each built
twice, on both architectures, in the cells `get1-serial`, `get1-paced`,
`get1-window` and `get1-train`. Small requests make the added work the largest
share. This rule is fixed before the run: the cost is accepted when, in every
cell on both architectures, the median over hosts of candidate to control is at
most 1.01 for CPU per request and 1.05 for p99. A cell where the second control
build differs from the first by more than 1% in CPU cannot answer the question
and is repeated. The screen's own 3% limit does not apply here. A miss in CPU
means the thread-local exchange is repaired and timed again.

**First run: missed in CPU.** [Run 53247282782](https://github.com/mkusaka/ritsu/actions/runs/53247282782),
median of candidate to control over hosts:

| Cell | CPU x86-64 | CPU ARM64 | p99 x86-64 | p99 ARM64 |
| --- | --- | --- | --- | --- |
| `get1-window` | 1.007 | **1.024** | 1.009 | 1.027 |
| `get1-paced` | **1.011** | **1.013** | 1.002 | 1.004 |
| `get1-serial` | **1.011** | 1.005 | 1.001 | 1.000 |
| `get1-train` | 1.009 | **1.018** | 1.009 | 1.019 |

The second control build was within 0.6% of the first in every cell's CPU, and
p99 was within its limit everywhere. A run of the control against itself was
cancelled with 32 of 50 jobs done: the rule does not use it, and other work
waited for the runners. The larger misses are where a poll carries many
requests, which points at the work per request and not at the exchange per
poll (inferred). Each HTTP/1.1 request took the book's lock to enter, again to
leave, and then the signal's lock to wake a supervisor that was not waiting. The
removal now signals only once a supervisor waits, which takes one of the three
locks of a request away.

**Second run: the miss stands.** [Run 53280401962](https://github.com/mkusaka/ritsu/actions/runs/53280401962)
timed `d1060ab8`, that change on `35cc82c8`, under the same rule. All x86-64
hosts reported; it was cancelled with 2 of 25 ARM64 hosts done, because one cell
over on one architecture decides and other work waited for the runners.

| Cell | CPU x86-64 | p99 x86-64 | CPU ARM64, 2 hosts only |
| --- | --- | --- | --- |
| `get1-window` | 1.010 | 1.010 | 1.023 |
| `get1-paced` | 1.010 | 1.008 | 1.027 |
| `get1-serial` | 1.006 | 0.996 | 0.996 |
| `get1-train` | **1.017** | 1.016 | 1.023 |

Removing the signal lock did not clear the CPU miss, so the integrator did not
accept that version's cost. The difference between runs (up to 0.8 percentage
points on x86-64) does not isolate the cost of that lock.

### Count and replace the H1 request entries

The before build is `412b08d8`, which includes the second run's signal fix and
the socket-owned seats. Stable 1.101.0 arm64 `ir-debug` on the release
`perf/connmem` `h1_screen` confirms where the old work came from:

| Old `handlers.rs` line | Ordinary request path | Frequency |
| --- | --- | --- |
| 127, 129, via 200 and 214 | Exchange the TLS owner around admission and retirement; includes 16/24 B copies in the emitted IR | Twice per request |
| 142, 149 | Lend and restore the TLS owner | Once per connection poll, not once per request |
| 178 | Acquire and release the book mutex | One lock, two RMW operations on the uncontended Linux mutex path |
| 182 | Insert the request in the B-tree; the compiler exposes a 632 B node allocation site and variable copies | Once per request; allocations depend on map occupancy |
| 246–247 | Acquire and release the mutex and remove the request from the tree | One lock, two uncontended Linux RMW operations, one removal |
| 251 | Wake the book waiter | Zero before shutdown after the signal fix |

The hosted [x86-64](https://github.com/mkusaka/ritsu/actions/runs/53310193348/job/165095391993)
and [ARM64](https://github.com/mkusaka/ritsu/actions/runs/53310193348/job/165095392322)
receipts reuse the `costgate` parser on a plain `serve` train (384 minus 128
replies), comparing `412b08d8` with `b7ae7b98`. They count self instructions
attributed to lines in `handlers.rs`, not out-of-line descendants or time.

| Architecture | Self instructions/reply | Linked RMWs/reply | Outlined RMW calls/reply | Fences/reply (mnemonic) | Book mutex acquisitions/reply |
| --- | ---: | ---: | ---: | ---: | ---: |
| x86-64 | 216.469 → 32 | 4 → 1 | 0 → 0 | 0 → 0 | 2 → 0 |
| ARM64 | 200.469 → 28 | 0 → 0 | 4 → 0 | 0 → 1 | 2 → 0 |

The old mutexes account for two acquire/release pairs (lines 178/185 and
246/249); tree insertion alone was 38/30 self instructions (x86-64/ARM64,
line 182). After the change the SC fence at line 220 is the one x86-64
locked instruction (not a mutex) or one ARM64 barrier; the seal load/branch
at line 221 is four instructions on each. The completion store and its
addressing take five instructions per reply on each (line 288). Line numbers
refer to each measured revision. The `costgate` ledger uses a hand-served H1
fixture, and the listener allocation/live-byte gate is a different census;
these diagnostic receipts do not qualify a lower value in either limits file.

H1 now writes a sequence word in the accept task's peer row, in place of the
TLS owner and per-request map entry. Entry and exit each store once, relaxed;
the entry also fences before it checks the seal. In ordinary requests there is
no book mutex, allocation or TLS exchange. The accept loop and
its task share the peer row instead of each storing a peer address. The socket
registration cannot hold it: it can be released by setup, or outlive the
handler after WebSocket handover. The listener monitor can span multiple
servers and has no per-connection identity. The arm64 release fixture's boxed
driver fell from 1,888 to 1,824 B; its 64 B shared peer allocation replaces a
32 B map value with an 8 B pointer. That is 24 B less per occupied row before
allocator rounding, not an RSS measurement.

At the force cut the supervisor sets the global seal and swaps each peer's
word to a sentinel while holding the cold book mutex. The fence orders the
announcement before the seal load: a worker that sees the book open cannot
have announced after its row was captured. A worker that sees the seal can
proceed only with the exact sequence captured by that swap; an announcement
that loses cannot invoke user code. A captured handler's completion replaces
the sentinel, and no post-cut publication can restore it. A scan therefore
only removes candidates; a sweep with no further removal gives a common cut
with the locked H2 map. H1 never needs a wake on retirement: the driver join
already waits for its handler to be destroyed. The SC ordering argument and
Rust drop order remain review obligations, separate from the Verus checks.

### The peer-row design passes the paired screen

[Run 53310193348](https://github.com/mkusaka/ritsu/actions/runs/53310193348)
qualifies `b7ae7b98` against `bbcf284b`: all 55 jobs succeeded and all 16
cell/architecture/metric checks passed, none inconclusive. For the historical
control, both builds matched active registry pins and features and used their
own archived lockfiles. These are medians over valid hosts, not the fastest
samples. The duplicate column is `present2/present` CPU, median [host range].

| Cell | Valid hosts/arch | CPU x86-64 / ARM64 | p99 x86-64 / ARM64 | CPU duplicate x86-64 | CPU duplicate ARM64 |
| --- | ---: | ---: | ---: | ---: | ---: |
| `get1-serial` | 10 | 1.005 / 0.995 | 1.001 / 1.000 | 1.001 [0.983–1.012] | 0.999 [0.947–1.024] |
| `get1-paced` | 25 | 1.006 / 0.997 | 1.005 / 1.004 | 1.003 [0.960–1.023] | 0.998 [0.923–1.045] |
| `get1-window` | 10 | 1.001 / 0.994 | 1.004 / 0.998 | 0.997 [0.986–1.012] | 0.999 [0.992–1.005] |
| `get1-train` | 10 | 1.001 / 0.989 | 1.005 / 0.990 | 0.998 [0.979–1.016] | 1.000 [0.991–1.008] |

The duplicate CPU medians were within 0.35% in every cell, despite larger
individual-host swings (especially paced). Three ARM64 rounds failed the
screen's peer check and were excluded; all hosts retained at least nine valid
rounds. Timing qualifies the tested commit, not the subsequent train merge.

### Exact allocation follow-up on the noon train

The [clean-build census](https://github.com/mkusaka/ritsu/actions/runs/53341914118)
compared `c8ae8745` (before morning), `44b3fd8e` (morning), and `ec8aba83`
(noon before repair). All three independent starts on each hosted Linux
architecture gave the same allocation results. Morning matched the earlier
revision. Noon added 16 requested bytes per reply with either header set,
without adding a request allocation. Connection opens went from 10.325 to
11.325 allocations per connection with the same total requested bytes;
idle connections retained 64 fewer bytes, both before and after any request.
An earlier census reused a binary and is not evidence for those differences.

- **Open:** [`Arc::new(ConnectionEntry)`](../crates/ritsu-http/src/serve.rs#L497)
  owns the peer identity and handler phase shared by the driver and the
  listener. The row cannot live in the socket permit: an upgraded or handed-off
  socket can outlive its driver. Release LLVM IR for the macOS census requests
  64 bytes at this allocation. Keeping it preserves the independent lifetimes
  and the listener's forced-cut snapshot without a per-request mutex.
- **Reply:** [`guarded` boxes the handler future](../crates/ritsu-http/src/transport/futures.rs#L22).
  At [the handler await](../crates/ritsu-http/src/server.rs#L1110) a listener
  must retain the guard until completion, cancellation or panic. Its
  [drop](../crates/ritsu-http/src/handlers.rs#L283) marks that exact phase
  complete. Mac release IR requests 1,280 bytes at the box before the book
  and 1,296 with the book. A hand-served connection has no row to hold:
  `c116e695` supplies a zero-sized registration there and still gives both
  listeners their actual guard.

[Run 53342510556](https://github.com/mkusaka/ritsu/actions/runs/53342510556)
compared the repair against the same morning head. The six standalone H1
first/reuse windows used 128 fewer requested bytes per 16 replies on each
architecture, with unchanged allocations, reallocations, RMWs and syscalls.
The exact H1 ledger check passed all three capture rounds on each hosted
architecture without a recorded value change. The separate listener census
at that revision still showed the +16 B per reply and one allocation per open
reported above.

The [open-path repair](trials/handler-peer-row.md#round-8-2027-01-04) keeps the
peer row but removes the redundant box before `spawn_wait`: the runtime
already allocates and pins a `Submitted` job. The seat holds the driver's
`ConnectionHandlers` instead of owning a second pointer to the same row.
[Run 53346056699](https://github.com/mkusaka/ritsu/actions/runs/53346056699)
recorded 10.325 allocations per open on both Linux architectures, under the
unchanged 10.5 limit. Both idle readings fell by 8 bytes from pre-repair noon.
The two served reply-byte limits now match the accepted 1,403 B and 1,857 B
census totals. Standalone fixed-window limits and the open and idle limits
are unchanged. These are exact counts and compiler allocation sites, not a
new timing verdict.

## Decisions before stabilization

Accepted by the integrator for the unstable listener. These do not certify
the server for release or supersede the adoption gate.

| Question | Decision | Cost to change later |
| --- | --- | --- |
| Which handler and names? | Keep typed `RequestExchange<S>` and `serve_requests` experimental; do not replace typed H1. Settle names with the [API review](api-review.md#owner-choices) before freezing | Renaming or erasing `S` later changes annotations and WebSocket splitters |
| What does absent ALPN mean? | HTTP/1.1 on mixed HTTPS only; use explicit h2-only setup when needed and never sniff | Changing the fallback disconnects older clients; a new explicit policy is additive |
| Is HTTP/2 WebSocket a release condition? | No. Keep RFC 6455 on HTTP/1.1 and defer RFC 8441 until stream-backed upgrades have flow-control, cancellation and admission tests | Later support adds a stream session variant; promising a raw socket for every upgrade would block it |
| How strict should common limits be? | Keep today's defaults, including fixed codec caps and the unset optional request count. The [receive window](http2-window-sharing.md) stays 1 MiB and cancels the oldest unread holder when a used-up window keeps another stream waiting | A new default changes which clients survive; changing accounting needs measured memory and executable checks |
| Keep the seven h2spec differences? | Yes (decision 0216). These are Ritsu's differences, not the comparison servers'. RFC 9113 allows the closed-stream handling without retaining closed-stream state. | The live-stream replay still requires the exact reset. |
| Keep the existing refusal report and connection-error GOAWAY behavior? | Yes. Retain `HeaderRejected` for budget refusals. Accept the documented best-effort GOAWAY loss on a connection error (decision 0607). | Graceful stop and age GOAWAYs still use their normal turns. |
| What must the release report promise? | Keep driver counts distinct from exact unfinished handler identities, in both versions, including handlers whose driver can be joined already | Accurate stream totals/stragglers need retained identities beyond driver drop, not another error string |
