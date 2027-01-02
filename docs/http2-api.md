# One handler for HTTP/1.1 and HTTP/2

**The native HTTP/2 server is experimental.** See the [one-server proposal](one-server.md)
for the public opt-in, WebSocket handoff, limits table and release questions.
The earlier bulk paths did
not clear the [bulk replay screen](http2-measure.md#bulk-replay) against hyper on
Tokio. The later request-cost candidate passed its [paired screen](http2-measure.md#final-paired-screen-verdicts),
which compared native versions, not Hyper. The combined integration branch was not timed.
The [replay manifest](../perf/h2-server/Cargo.toml) still builds the same server
sources for internal peer tests and benchmarks. `ritsu-http/unstable-h2`
exposes `ritsu_http::requests` for use by the prototype, not as a stable API.
Use one owned `RequestExchange<S>` per request
and keep `serve`, `serve_with`, `Exchange<S>` and typed upgrades as they are.
The experiment succeeds if one service works over both protocols, the
listener shares admission and shutdown, and existing HTTP/1.1 callers need
no change. It does not establish the [performance or adoption gate](http2-design.md#is-it-worth-maintaining).

## Limits that applications meet

HTTP/2 follows these fields of `ServerConfig` (`ServeConfig::connection`):
`max_body_bytes`, `body_timeout`, `min_body_rate`, `write_timeout`,
`min_response_rate`, `idle_timeout` and `drain_timeout`. A slow body or
response loses its stream, a stuck transport the connection. The driver checks
before each bounded I/O turn and arms its timer for the earliest wire,
protocol-stream or shutdown deadline when it parks, with millisecond
resolution. After both wire halves finish, a still-live handler is canceled
on the first turn at or past the 300 s age limit. The parked driver's patrol
adds at most one second of alarm slack for that retained seat; scheduler
service and joining the canceled handler can take longer. See the
[deadline review](http-deadlines.md#review-follow-up).

**The deadlines of a frame and of an idle connection are checked before input
is read.** If the worker was blocked past one, input that has arrived meanwhile
is not read, and the connection ends. After `idle_timeout` GOAWAY names the
last stream that was admitted, so a client can safely repeat a later request
(RFC 9113, section 6.8). HTTP/1.1 instead lets a ready first-byte read win the
poll that observes idle expiry. No extra look follows an elapsed idle timer.

These values are **fixed**. No field changes them:

| Limit | Value | At the limit |
| --- | --- | --- |
| Whole stream, from its request head to the end of the response | **300 s** | Reset with CANCEL. A longer download or upload is cut, however fast it is |
| One upload, even with `max_body_bytes = None` | 4 GiB less 1 byte | Reset with CANCEL |
| Preface, one frame, one field block, reply to our SETTINGS | 10 s each | Connection ends |
| Reply to the PING behind the first GOAWAY of an old connection | 10 s | The last stream is fixed |
| Concurrent streams, handlers | 100, 127 | More are refused |
| Queued output | 32 KiB per stream, 1 MiB per connection | The sender waits |
| Protocol memory of a connection | 16 MiB | New work is refused |

A smaller `header_timeout` shortens the wait from the first complete HEADERS
frame to END_HEADERS, not the fixed per-frame or preface deadline. A smaller
`body_total_timeout` bounds cumulative application read time; the 300 s cap
still bounds the entire stream. H2 applies [configured head and trailer limits](one-server.md#one-policy-wire-specific-enforcement)
to validated metadata, after the fixed HPACK caps. H1 chunk limits and
`max_drain_bytes` do not apply to H2.

`max_connection_age` (one hour by default) means what it means on HTTP/1.1:
the connection starts retiring at that age, and no running exchange is cut
for it. It counts from the driver's first turn, which starts with the connection, and no
second setting exists.
The driver follows the graceful shutdown of
[RFC 9113, section 6.8](https://www.rfc-editor.org/rfc/rfc9113#section-6.8):

1. At the age it sends GOAWAY with last stream 2³¹−1 and NO_ERROR, then a PING.
   Streams are still admitted, so a request that left before the notice arrived
   is served.
2. On the reply to that PING, or 10 s after the notice, it sends GOAWAY with the
   last admitted stream. Later streams are ignored. The client may repeat them,
   as they reached no handler.
3. Admitted streams finish under their own limits, the 300 s stream age among
   them. With no stream left the connection closes. It waits at most
   `drain_timeout` to write what it still owes the peer, which is only control
   frames, and then discards input for at most `drain_timeout` as every close
   does. A peer that does not take those bytes in that time loses the socket at
   once, without that discard.

No frame of the peer moves either deadline: a request, reset, PING, SETTINGS or
WINDOW_UPDATE can only reach the one fact that the PING was answered, which
shortens the round trip. The connection therefore ends by the age plus 10 s,
300 s, one 1 s patrol of the parked driver and `drain_timeout`, plus the
scheduling and the joining of cancelled handlers. A handler that never returns
from a poll is outside that bound. The [machine proof](http2-output-proof.md#connection-age)
covers the two deadlines and the cut; the bound as a whole is
[tested](../crates/ritsu-http/src/h2/acceptance.rs), not proved. Age does not
cancel detached work, see the [connection decision](accept-scope.md).

Unlike HTTP/1.1, `body_timeout` and `min_body_rate` count real time, not just
time in a read: a handler that leaves a full window unread for 30 s loses its
stream by default. Relax both for such handlers. An already decoded END_STREAM
ends upload pacing: buffered DATA and trailers remain readable after the former
stall deadline, subject to the separate stream age limit and to the rule for a used-up window below. The rate check starts after
its grace but averages from the start of demand; grace is not added to time
earned by transferring bytes as it is in HTTP/1.1. The driver truncates stall
and rate grace durations to whole milliseconds with a minimum of one tick.

**A used-up connection window.** The connection has 1 MiB of receive credit. When
all of it is unread upload bytes and another stream could send, the oldest
stream whose handler has taken nothing for `body_timeout` is reset with CANCEL.
A handler that reads late keeps its body while credit is left, and one that reads
at least once per `body_timeout` is not chosen. See [the
rule](http2-window-sharing.md#what-ends-a-stall).

### Held streams can fill the server's budget

A known limit. `ServeConfig::protocol_budget` (512 MiB by default) holds the
protocol storage of all connections, HTTP/1.1 ones too, and
`max_connections` is 1024 by default. A handler that neither reads nor answers
keeps its stream for up to 300 s. So about **143** connections of 100 such
requests without a body, or **111** with 1 MiB of unread bodies each, fill the
default budget (3.7 and 4.8 MB a connection, small heads; the first counted, the
second calculated). Large request heads add at most 1 MiB to a connection, see
below, so about **112** connections of large heads without bodies fill it
(calculated). Then new connections and streams are refused, uploads that need a
page are reset and responses that need memory fail, until the streams are read,
answered, closed or 300 s old. A hostile client can repeat it.

For an operator:

- Only `protocol_budget` of at least `max_connections` × 16 MiB (16 GiB at 1024)
  rules this out. With less, lower `max_connections` to `protocol_budget` / 16
  MiB, or accept the risk and size for large heads: 4.8 MB a connection without
  bodies.
- Lower `ServerConfig::limits.head_bytes` to what your clients send. A refused
  head keeps only the fixed 32 KiB of its stream until its reply is flushed.
- Limit connections per client in front of the server.
- Give handlers their own deadline, and read or answer the body.

**Open heads of one connection: 1 MiB.** What the open request heads keep beyond
the fixed 32 KiB a stream (names twice, values, and 36 bytes a field) may add up
to 1 MiB. A stream whose head does not fit is reset with REFUSED_STREAM before
any handler, which a client may retry; the connection and its other streams go
on, before the SETTINGS ACK too. `Event::HeaderRejected` reports it with
`Error::Http2(Refused)` and `Stats::header_limit_rejections` counts it. A head
counts until the handler's endpoint is gone and the driver has let the stream go,
which can be after the response is on the wire. One stream is never refused:
the largest head that the codec accepts keeps less than 200 KiB.

A client with 17 concurrent heads at the 64 KiB cap is now refused one; a client
whose heads average at most 10 KiB on 100 streams does not notice. Each refusal
is one of the 64 local resets a second that the protocol layer allows. A burst
past that ends the connection with ENHANCE_YOUR_CALM, as for any other refusal:
100 heads of 64 KiB sent at once do that.

## Bulk results

Server CPU per request divided by hyper on Tokio, host 1 through 4 in order.
`6f5d44a0` [x64](https://github.com/mkusaka/ritsu/actions/runs/52621528542)
and [ARM Neoverse-N1](https://github.com/mkusaka/ritsu/actions/runs/52621537594)
versus **separate runs** of `6ec930fc`
([x64](https://github.com/mkusaka/ritsu/actions/runs/52595898614),
[ARM](https://github.com/mkusaka/ritsu/actions/runs/52595905893)). These are
medians of seven within-round ratios, not paired comparisons across revisions.

| Workload | Transport | x64 earlier | x64 bulk | ARM earlier | ARM bulk |
| --- | --- | --- | --- | --- | --- |
| Download 1 MiB | plain | 1.93 2.16 2.03 2.11 | 1.07 1.11 1.09 1.09 | 1.81 1.79 2.06 1.92 | 1.15 1.13 1.20 1.15 |
| Download 1 MiB | TLS | 2.01 2.53 2.24 2.00 | 1.08 — 1.10 1.10 | 1.70 1.58 1.74 1.64 | 1.12 1.19 1.13 1.08 |
| Upload 1 MiB | plain | 1.58 1.36 1.45 1.50 | 1.10 1.25 1.08 1.12 | 1.44 1.70 1.36 1.40 | 1.08 1.09 1.18 1.09 |
| Upload 1 MiB | TLS | 1.49 1.27 1.52 1.50 | 0.98 1.19 0.93 0.98 | 1.36 1.35 1.42 1.35 | 1.13 1.12 1.10 1.13 |
| Serial 64 B | plain | 1.40 1.08 1.06 1.31 | 1.19 1.37 1.15 1.20 | 1.02 0.99 1.08 0.95 | 1.13 1.11 1.09 1.16 |
| Serial 64 B | TLS | 1.20 1.15 1.06 1.32 | 1.21 1.30 1.21 1.19 | 1.12 1.03 0.96 1.02 | 1.13 1.16 1.05 1.09 |

The dash excludes a six-round cell. At 100 streams the client screen left
no complete host on either transport. [Host results](../perf/h2-native-results.csv)
include idle connections, p99, throughput and hyper on Ritsu. Keep 16 KiB
DATA, owned writes, page transfer and half-window grants together for
replay. Neither individual effects nor the 10% benefit with at most 3%
regression against Tokio have been demonstrated.

## Serial reply cost

The most frequent counted response operations are budget updates, not writes.
For `start` / static 64 B `write_owned` / `finish`, the successful uncontended
path makes **16 counter updates**: reserve and release two counters for the
header scratch space, then three for each nonempty command (server,
connection, output). The empty finish costs none. This is a source count in
[the facade](../crates/ritsu-http/src/h2/api.rs) and [mailbox](../crates/ritsu-http/src/h2/mail.rs),
not a count of retries or CPU cycles. The static payload avoids an allocation,
not its charge. The [command replay](../crates/ritsu-http/src/h2/pipeline.rs)
(`cargo +stable test --locked -p ritsu-http --lib serial_response_counts -- --nocapture`)
now counts [**8 mailbox locks**](http2-native-turns.md#first-receipt-check), **1 driver signal, 1 wait and 1 write** from publication
through receipt, excluding admission and teardown. It copies the body into
the command instead of retaining a static slice. Counts cannot rank CPU time.

Reject a direct scratch handoff. Unlike the input page swap, `start` holds
16 KiB of memory **without output credit**. Moving that charge into `Command`
would bypass the 1 MiB queue cap. Claiming output up front instead can stall
before encoding and charge 16 KiB even when a short head fits. The encoder's
Vec can also have spare capacity: moving it and charging only length is unsafe
for the budget. `respond` even shares one charge between two blocks.

Reconsider for `start` alone with a [ledger](http2-output-proof.md) transition
that shrinks to exact retained storage, adds output only on admission and
preserves the memory owner across full-queue retries and cancellation. This
would take 8 head counter updates (2 claims, 2 refunds on shrink, 1 output
claim, 3 final refunds) instead of 10, or 14 instead of 16 per reply. It needs
new accounting and retry controls, not just a move. It removes no mailbox lock
or signal; avoiding the command copy may still require a Vec resize. These
are predictions, not measured savings. Keep the existing copy and charges.

## What the application writes

```rust
use ritsu::io::{PollRead, PollWrite};
use ritsu_http::{Error, Response, ServeConfig, proto::Status,
    requests::{serve_requests, Protocol, RequestExchange}};

async fn echo<S: PollRead + PollWrite>(mut x: RequestExchange<S>) -> Result<(), Error> {
    if x.request().path() != "/echo" {
        return x.respond(Response::new(Status::NOT_FOUND)).await;
    }
    let body = x.read_to_end(8192).await?;
    x.respond(Response::new(Status::OK).body(body)).await
}
```

For TLS, configure the server to offer `h2` then `http/1.1`. Given a
`ritsu_tls::Acceptor`, listener, runtime and shutdown token:

```rust
let setup = move |tcp| {
    let acceptor = acceptor.clone();
    async move {
        let tls = acceptor.accept(tcp).await?;
        let protocol = Protocol::alpn(tls.alpn_protocol())?;
        Ok((tls, protocol))
    }
};
serve_requests(listener, runtime.spawner(), ServeConfig::default(), stop, setup, echo).await?;
```

This is the shape of `serve_with`: setup runs once per connection and returns
one extra value. TLS stays outside the HTTP crate. The callback is trusted to
pass the **negotiated** protocol, not the offers. `h2` selects HTTP/2;
`http/1.1` or no ALPN selects HTTP/1.1. Unknown selections, including `h2c`,
are errors. A handshake failure never selects plaintext. A dedicated h2-only
TLS endpoint should require `Some(b"h2")` and reject absence in setup.

For cleartext use `|tcp| async move { Ok((tcp, Protocol::Http11)) }`.
Choose `Protocol::H2` explicitly on a prior-knowledge listener. No sniffing,
HTTP/1.0 service, h2c Upgrade, CONNECT tunnel, server push or retry as the
other protocol after a bad preface. The facade allows the HTTP/1.1 WebSocket
upgrade; the existing typed API remains the place for other upgrades. See the
[runnable example](../crates/ritsu-http/examples/requests.rs):

```sh
cargo +stable run -p ritsu-http --features unstable-h2 --example requests
# Or, on a separate run, prior knowledge only:
cargo +stable run -p ritsu-http --features unstable-h2 --example requests -- h2c
```

## Why an exchange rather than a returned body?

The alternative would give the handler an owned incoming stream and require
it to return an outgoing response. The same service would look like this
(sketch, not a second API):

```rust
async fn echo(mut request: Incoming) -> Result<Response, Error> {
    if request.path() != "/echo" {
        return Ok(Response::new(Status::NOT_FOUND));
    }
    let body = request.read_to_end(8192).await?;
    Ok(Response::new(Status::OK).body(body))
}
```

This resembles [hyper 1.13.1](https://docs.rs/hyper/1.13.1/hyper/service/trait.Service.html):
the caller returns a body whose data and trailer frames the server polls for
backpressure. Dropping the producer cancels it; dropping unread input requires
a separate drain/reset policy. A streaming echo would have to move input
into a response producer and keep both lifetimes and errors coupled. Like
[axum 0.8.4](https://docs.rs/axum/0.8.4/axum/handler/trait.Handler.html),
returning a value makes ordinary replies convenient, but routing, extractors
and response conversions are not the problem here. **Choose the exchange**:
streaming stays in one async function, with no new body trait, producer task
or channel. A handler can alternate reads and writes and observe write errors.
The cost is an explicit finish and runtime checks for invalid call order.

## Handler contract

- The handler is `Fn(RequestExchange<S>) -> F + Send + Sync + 'static`, where
  `F: Future<Output = Result<(), Error>> + Send + 'static`. H1 runs serially;
  H2 can call the same function concurrently on one connection. The H1 arm
  keeps the transport type and adapts polling to `AsyncRead` and `AsyncWrite`.
  A validated HTTP/1.1 WebSocket upgrade can take that transport out of HTTP.
- `request()` borrows validated method, raw target, path/query, optional
  request scheme, authority, regular headers, optional declared length and
  protocol. An origin-form H1 request need not carry a scheme. Scheme is not
  evidence of TLS. H1 checks absolute authority against Host; H2 validates
  `:authority`/Host and joins cookie crumbs. `peer()` is the TCP peer.
- `read` returns a piece; zero for a nonempty destination means EOF. Inspect
  `trailers()` then. First read handles `100-continue`. A pending data read
  takes no bytes; cancelling `read_to_end` loses the collected prefix. The
  body limit is `max_body_bytes`, 1 MiB by default. `limit_body` and
  `read_to_end` only lower the remaining allowance. A declared excess or a
  probe past the allowance tries 413 before commitment, on both protocols.
  What nobody reads stays within the H2 stream window of 65,535 bytes. A
  reset can preclude an HTTP error response.
- Every response head carries `Date` unless the handler set one, from the same
  cached text as H1. The built-in 500 for a missing reply and 501 for CONNECT
  are fixed bytes without it, which [RFC 9110 §6.6.1](https://www.rfc-editor.org/rfc/rfc9110#section-6.6.1)
  permits for 5xx.
- `respond` sends the existing `Response`. For a stream use `start(status,
  headers, length)`, `write` and explicitly `finish`, or for unknown length
  `finish_with_trailers`. HEAD suppresses data. Fixed lengths are checked.
  `start` and `write` promise acceptance in order, not delivery. After success
  the caller may reuse its bytes. H1 currently flushes each piece; H2 can
  still have the whole piece queued. Like yielding a body frame to hyper
  1.13.1, acceptance does not imply peer consumption. Unlike a returned body,
  the handler explicitly awaits the final local flush in `finish`,
  `finish_with_trailers` or `respond`. A successful flush through the end
  of this stream's final frame suffices even when the next stream's frame
  is blocked. There is no separate flush method.
- H2 allows two waiting nonfinal commands (head plus first piece, or two
  pieces), one active command and one terminal slot. They share 32 KiB
  per stream even with trailers. DATA can use 16 KiB, encoded field blocks
  still at most 8 KiB. Tiny writes cannot grow the slot count. The bounded
  wire batch is separate.
  A full queue waits, and so does a stream that finds the 1 MiB of queued
  output of its connection in use. The driver wakes it once a page fits.
  Exhaustion of the connection or server memory budget still fails the send.
  A slow peer sees only an ordered prefix as both windows permit, then
  more on credit. Empty final DATA needs no credit. Read consumption returns
  credit. A blocked stream does not block selection of eligible siblings;
  a blocked transport affects all streams. Progress deadlines and the
  300 s lifetime still apply. Application allocations are not bounded here.
- An accepted piece can still fail. Once the driver closes the mailbox the
  next send or outstanding finish fails, unless the handler is cancelled
  first. A successful finish is not a peer acknowledgement. Dropping an
  unpolled send does nothing; dropping a pending send abandons the stream,
  including queued pieces of a larger write. Committed bytes can still
  reach the peer. Dropping an unfinished exchange is not a flush.
- Early H1 replies drain within the existing limits or close. H2 flushes
  END_STREAM before cancelling unread input with NO_ERROR. A later read of
  that input fails, it does not report the end of the body. Never retry a
  cancelled write (including an interim response): a prefix may be visible.
  A broken H1 write loses the connection; a dropped pending H2 send closes
  that stream's mailbox. A peer reset requests child cancellation. Missing
  replies normally become 500; errors after commitment can truncate. Unlike
  H1, H2 does not implicitly finish an unfinished streaming response on return.

### Bulk bodies

Proposal under `unstable-h2`: `write_owned(Cow<'static, [u8]>)` has the same
length checks, cancellation and flush contract as `write`. A static slice
can be split without copying. An owned vector of at most 16 KiB (including
one supplied to `respond`) can move as a unit. Spare capacity is trimmed.
Larger vectors and ordinary borrows are copied into bounded commands, not
shared by reference: cancellation must not leave a large allocation behind
one pending byte. H1 still uses its existing writer.

Keep small DATA in the codec. At 256 bytes of DATA or more, move the
command into one of two inline slots, each with its own nine-byte header.
Offer the codec prefix and both header/body pairs in one vectored write:
at most five slices, 3 × 16,393 bytes, below the 64 KiB TLS input limit.
Rotate by frame, skipping blocked streams but never bypassing a ready small
reply to fill the second slot. No timer or extra producer turn to fill it.
The 32 selections and 96 KiB output allowance still bound one turn.

Advance by the reported count even inside a header. A partial window grant
borrows a range; on acceptance return the same allocation to its live stream.
Keep each active command in the 32 KiB total until its last byte, even when
the next command is loaded. A reset cannot remove committed bytes. Return
space together only when the same write completes both commands of a stream;
one completed page is enough to wake a waiter. Only a flush through the
individual terminal offset completes a receipt. See [counts](http2-measure.md#warm-download-replay).

`read_chunk()` proposes the reverse transfer. It returns a `Vec<u8>` (empty
at EOF). The application owns that storage and must bound what it keeps.
For large unpadded DATA spanning reads, check the whole header at a frame
boundary, move the initial fragment down once and read the rest directly
into that page. After a nonfinal split, offer room for two nine-byte headers
and a 16-byte remainder. This keeps a short remainder from needing its own
body read, while moving only a bounded prefix of the next full page. Charge
before handing off the page. Large directly collected pages move even if a
previous page has room; small frames still pack. Split headers and padding
can fall back to the incremental codec. A partial `read` before `read_chunk`
can require compaction. With less than one page of body allowance left,
use `read` including its one-byte overflow probe.

Release to pending credit as before. In the cadence trial, WINDOW_UPDATE is
due at half the remaining advertised window or when that window is spent.
Flush both releases when draining a stalled stream until the peer resumes
(D14), and return connection credit promptly after a failed page reservation
or discarded DATA on a closed stream. Pair ready grants and the next ready
response within the output selection limit; do not defer ordinary connection
credit when the peer has less than one DATA frame of room. A bounded ready
read batch marks each mailbox once; it never waits for a second page. The [verified
selection](http2-proof.md#from-single-calls-to-histories) in `grant_coalesced`
leaves all credit intact on deferral. Only `grant` moves pending credit to
free, and it suppresses stream grants after remote end.

### Acceptance experiment

Against one flush per frame, predict one transport write and one handler
wait for a serial 64-byte streaming reply and fewer than 130 waits for
1 MiB with full credit. Count ready writes, dependent waits, payload boxes
and copies, not syscalls or time. Reject on any ordering, deadline, cleanup
or limit regression. Keep adoption open pending the [native screen](http2-measure.md).

### One hundred ready replies

At `9456fa1d`, [ARM run 52579609012](https://github.com/mkusaka/ritsu/actions/runs/52579609012)
reported 58–74k native small replies/s plain and 50–65k over TLS on four
hosts in cell 2. Both hyper arms hit the client CPU exclusion. Their rates
are lower bounds, not paired comparisons. Test one cohort of 100 streams,
all ready before selection, with 64 bytes each and full credit. Count driver
turns, direct child polls, wakes, mailbox locks, payload boxes and transport
writes. Aim for one write per output turn and one wake per waiting child;
reject any loss of a receipt, reset, budget, deadline or turn bound. A cohort
is not the closed-loop benchmark; use the native screen for performance.

`cargo +stable test --locked -p ritsu-http --lib
hundred_ready_replies -- --nocapture` compares the single-stream batch
(`86147cc6`) with sharing the batch across streams. For the original control,
the same cohort drove the `9456fa1d` production driver, mailbox, slot and
wire sources with the current frame crate through its original `send` API.
All 300 frames were checked in every arm. For 100 replies, the original
needed **300 writes, 400 child polls and 300 child wakes**; gathering takes
**10 writes, 200 child polls and 100 child wakes**. Both used 61 driver
turns and 200 payload boxes. This is an in-memory transport, not a TCP trace.
The incremental change from `86147cc6`, per reply:

| Operation | Before | Shared |
| --- | ---: | ---: |
| Transport writes | 1.09 | 0.10 |
| Driver polls (explicit turns) | 0.61 | 0.61 |
| Response future polls | 2.98 | 2.00 |
| Child waker calls | 1.98 | 1.00 |
| Driver waker calls on initial publication | 0.01 | 0.01 |
| Calls to notify the driver, including retirement | 6.00 | 0.11 |
| Mailbox mutex acquisitions | 72.49 | 13.00 |
| Nonempty command allocations | 2 | 2 |

One read, 50 admission turns (two blocks each), ten output turns (32 frames
at most) and one cleanup turn. The harness joins the tasks handing off the
endpoints, registers one driver waiter for the burst and polls the response
futures again only on wake. It checks all 300 frames and both ledgers. The
old frame cap split nine replies; their last DATA needed another write.
Now a turn encodes ready siblings directly into the same bounded buffer.
No waiting to fill it and no second copy for gathering. The original body
copy into an owned command and one into the codec remain. The driver still
scans live records but locks only changed
mailboxes or expired streams. Each producer marks its mailbox before a
release swap on the connection flag. Clearing it with acquire before the
scan observes those publications; a later publisher owes a new notification.
Only a waiting producer needs a space wake. A finish waiter needs just its
receipt or cancellation. These are replay counts, not task scheduling,
allocator or syscall traces. Excluded: runtime and Notify internals, setup,
HPACK scratch, wire buffer growth and TLS records. The inline queue adds no
allocation; the retained wire buffer grows geometrically up to its allowance.

**Reject a shared receipt.** It held up nine completed replies when the
transport blocked on the tenth. Keep each terminal byte offset on its
existing stream record (at most 32 ends in one batch). Count all bytes,
including the initial settings and frame headers. The committed frontier
advances at selection, but the flushed frontier advances only on successful
flush, to committed bytes minus the immutable unwritten suffix. Never append
after partial progress. Release only ends at or below this frontier. A reset
invalidates its own unflushed receipt even if the protocol has retired its ID;
it must not splice out bytes or refund committed credit. The tests stop one
byte before and exactly at ends one and nine, hold the next write pending,
reset a middle stream and fail a flush. These are not proofs of the mapping.

**Prior art.** [h2 0.4.21](https://docs.rs/crate/h2/0.4.21/source/src/codec/framed_write.rs)
and [tokio-util 0.7.20](https://docs.rs/crate/tokio-util/0.7.20/source/src/codec/framed_impl.rs)
buffer small frames before flushing. Keep that idea and, like the
[nginx send chain](research-http2.md), gather owned large payloads across streams. [hyper 1.13.1](https://docs.rs/crate/hyper/1.13.1/source/src/proto/h2/mod.rs)
waits for actual data before reserving credit (issue 4003); likewise debit
only on selection. Tokio 1.55.0 Notify and smol's async-executor 1.14.1
coalesce signals; as in async-task 4.8.0, even a redundant publication must
synchronize. Keep our single waiter and mailbox lock rather than adding a
channel. The h2 reset and missed-wake fixes, Tokio's waker replacement test
and async-channel 2.5.0's close-wakes-sender test motivate checking reset,
changed waiters and timeout with accepted bytes. No scheduler or I/O changes.

**Broken pipe attribution.** In `9456fa1d`, `perf/receive/src/bin/h2bench.rs:168`
unwraps the **Tokio server** result. The hyper-on-Ritsu call is at 181 and
native enters `serve_requests` at 195 or 211. The client checks every body,
waits at `done`, then aborts connection drivers before dropping senders. A
late server write can therefore race teardown; a client driver that already
finished fails the sample. The reported line excludes native, but without
barrier-correlated logs it cannot date the three failures within that arm.

## Connection memory

Criteria before measuring: admit 1,024 simultaneous idle connections of either
protocol within 512 MiB and make 10,000 configurable. Count live allocation
bytes at idle, not RSS. Reject a design if those exceed the charge, concurrent
growth crosses the ledger limit, a waiter needs another waiter's reservation,
or stalls, cancellation or reuse defeat the existing limits or cleanup.

1. Control: reserve 5 MiB even for H1. A peer can tie up a full H2 receive
   window and two partial pages per stream without sending anything. Only
   102 idle connections fit.
2. Smaller windows still allow the initial 65,535 connection bytes and do
   not bound HEADERS. Credit already granted cannot be recalled on idle;
   keeping it reserved after a burst penalizes reuse.
3. Charge parser storage and reserve H2 DATA pages before retaining them. A peer
   can fill granted credit only while pages fit; otherwise reset the upload.
   Keep head admission independent of flow control. This preserves
   window sizes without a queue of connections holding partial reservations.

[hyper 1.13.1](https://docs.rs/crate/hyper/1.13.1/source/src/proto/h2/server.rs)
configures h2 for 200 streams, a 16 KiB header list and 1 MiB connection
and stream windows, up from the [h2 0.4.21](https://docs.rs/crate/h2/0.4.21/source/src/frame/settings.rs)
initial window of 65,535 bytes. Go 1.27.3 defaults to [1 MiB for both receive
buffers](https://github.com/golang/go/blob/go1.27.3/src/net/http/internal/http2/config.go),
[250 streams and a header limit derived from 1 MiB](https://github.com/golang/go/blob/go1.27.3/src/net/http/internal/http2/server.go).
These per-connection settings alone do not bound aggregate retention.

**Choose 3.** H2 reserves 448 KiB: allow 48 KiB for read and frame buffers
(plus framing), 64 KiB for a fragmented block, 256 KiB for decode scratch
and the remainder for HPACK state, bounded stream tables and controls.
These are conservative allowances, not separate allocations. A new stream
needs another 256 KiB before admission, reduced to retained fields plus a
32 KiB mailbox and trailer allowance. Failure means bounded HPACK processing
and REFUSED_STREAM, with the existing pre-ACK GOAWAY rule; a head past the
[1 MiB of open heads](#held-streams-can-fill-the-servers-budget) is refused the
same way without that GOAWAY. Advertised credit
is unchanged. Every retained DATA page, even one byte in a new page, needs
16 KiB **before** allocation. If that fails, reset the upload with CANCEL,
close its mailbox (a read fails rather than returning EOF) and return unread
credit to the connection only. A stream that this DATA frame has already closed
has nothing to reset; the next flush ends the read with the error. Siblings can continue, but still need budget
for new allocations. Discards and resets [have limits](http2-design.md#proposed-defaults-and-boundary-tests);
exceeding them ends the connection with best-effort ENHANCE_YOUR_CALM GOAWAY.
**Known limit:** the GOAWAY of a connection error gets one write attempt. A socket
with earlier output still waiting, or one that takes only part of the frame,
gets no second one: the peer sees the connection end with no GOAWAY or with a
cut frame. It learns neither the error code nor the last stream ID, so it cannot
tell which requests were left unprocessed.
A read that empties a page, discard or cancellation drops its charge. A stalled body still times
out at 30 s. When streams and their owners are gone only the base remains.

H1 reserves 226,544 bytes by default: 64 KiB for transport, read-ahead and
fixed state, one start line, and twice the sum of head, trailer and chunk-line
limits plus two sets of 12-byte field prefixes (one spare entry per set).
The factor of two allows vector growth. Body reads stream; a handler's
collection and application-generated responses are not parser storage.
Overflow or a reservation over 16 MiB rejects setup, even for custom limits.

Each claim uses checked atomic addition conditional on the resulting total,
server first, then connection, then queued output. Failure rolls back earlier
claims. No connection waits for memory or holds a lock across an await.
Concurrent attempts can conservatively fail, not overbook. At 1,024 idle H2
connections the default leaves 64 MiB for growth. For 10,000 idle connections
on a 64-bit host, set `config.max_connections = 10_000` and
`config.protocol_budget = 5usize << 30` (5 GiB); provision descriptors and
runtime seats separately. Neither setting guarantees 10,000 busy clients.

## Limits, clock and shutdown

One call to `serve_requests` owns one accept loop and one protocol budget.
Both protocols share the same connection semaphore (default 1,024), runtime
capacity, handshake deadline (10 s), monitor, abort and shutdown tokens. A
seat is held from acceptance through destruction. The budget is charged after
setup, before parsing. It is not shared across separate calls/listeners.

- Both paths draw from `ServeConfig::protocol_budget` (512 MiB by default)
  with a 16 MiB connection cap. This bounds protocol charges, not RSS. TLS,
  kernel buffers, allocator overhead, tasks and application allocations need
  independent sizing.
- Keep the [driver limits](http2-design.md#proposed-defaults-and-boundary-tests),
  including 100 streams, 127 child slots, 1 MiB queued output, 10 s for
  preface/partial frames and 300 s absolute stream lifetime. Idle, stall and
  rate limits [follow the settings of H1](#limits-that-applications-meet).
  The driver never waits for a free child slot. The runtime must have room
  for connection tasks **and** children.
- One monotonic origin per H2 connection. Read elapsed milliseconds each
  turn; arm one cancellable runtime timer for the earliest of the next second,
  wire deadline and grace deadline. No ticker task or simulated time in the
  server. In the absence of other events this requests roughly one wake per
  idle second; that is a scheduling estimate, not measured CPU cost. Replays
  keep their exact millisecond clock. A blocked worker can still delay polls.
- Shutdown stops acceptance and cancels `shutdown_token()` for both arms.
  H1 stops reuse; H2 stops admitting streams and sends GOAWAY. The outer
  loop enforces one grace period (30 s), then aborts and allows 5 s cleanup;
  `ServeConfig::abort` cuts grace short. `ServeReport` distinguishes unfinished
  drivers from admitted handlers still being destroyed, named by connection and
  stream. Dropping a driver cannot lose an active handler's identity. The
  listener cannot preempt user code or join arbitrary tasks started by it.
  As on H1, a client that leaves between requests did not fail, nor did an
  idle connection that times out: it ends with GOAWAY(NO_ERROR). If every
  response was flushed, handlers that are still busy may finish within
  `ServeConfig::cleanup`, and then they are cancelled. H1 sets no such limit.
  The socket is closed first, but the seat and the charges stay until then, so
  short connections can hold them that long if handlers work on after replying.
  With any response unfinished, leaving cancels all handlers at once.
  `failed` counts a client that leaves a request unanswered or a frame or
  field block unfinished, a missed deadline and a protocol error. These still
  share a connection count; do not read it as a count of malformed requests.
  Fatal HTTP/2 failures carry the wire code and are reported at `Stage::Protocol`.

## Evidence and owner decisions

The [loopback tests](../crates/ritsu-compat/tests/requests.rs) use the locked
hyper client, real TCP and TLS with a test CA. They check the negotiated
protocol and exact 9,000-byte echo, cleartext early replies, limits, trailers,
absent ALPN and two simultaneous TLS handlers finishing on shutdown.

```sh
cargo +stable test --locked -p ritsu-compat --features hyper --test requests
cargo +stable test --locked -p ritsu-compat --features hyper --test h2_driver
cargo +stable test --locked -p ritsu-http --lib
cargo +stable test --locked -p ritsu-http --features unstable-h2 --test idle_memory -- --nocapture
```

`idle_admission_for_each_protocol` holds admission records, not sockets.
`concurrent_growth_cannot_overbook` keeps every successful page reservation
until all 40 threads finish, so the final sum is the peak. `idle_memory`
counts live allocator requests across 16 real keep-alive connections after
one response each, including runtime overhead. This sample checks headroom,
not a worst-case proof. A future smaller-window trial can reuse the native
arm of the [CI upload comparison](http2-measure.md).

These are tests, not proofs or timings. The [seven h2spec differences](http2-design.md#h2spec-differences)
remain. No new runtime dependency, client, HTTP/3 support or change to the stable server.

See the [integrator's decisions](one-server.md#decisions-before-stabilization)
and the [compiled TLS example](serve-both.md). Apply the gate against both
hyper arms and unchanged H1 before shipping.
