# One handler for HTTP/1.1 and HTTP/2

**Proposal, not a release decision.** Add `ritsu_http::requests` behind the
non-default `unstable-h2` feature. Use one owned `RequestExchange` per request
and keep `serve`, `serve_with`, `Exchange<S>` and typed upgrades as they are.
The experiment succeeds if one service works over both protocols, the
listener shares admission and shutdown, and existing HTTP/1.1 callers need
no change. It does not establish the [performance or adoption gate](http2-design.md#is-it-worth-maintaining).

## What the application writes

```rust
use ritsu_http::{Error, Response, ServeConfig, proto::Status,
    requests::{serve_requests, Protocol, RequestExchange}};

async fn echo(mut x: RequestExchange) -> Result<(), Error> {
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
HTTP/1.0 service, Upgrade (including h2c), CONNECT tunnel, server push or
retry as the other protocol after a bad preface. The new H1 entry rejects
Upgrade requests with 400; the existing typed API remains the place to
upgrade. See the [runnable example](../crates/ritsu-http/examples/requests.rs):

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

- The handler is `Fn(RequestExchange) -> F + Send + Sync + 'static`, where
  `F: Future<Output = Result<(), Error>> + Send + 'static`. H1 runs serially;
  H2 can call the same function concurrently on one connection. The H1 arm
  boxes the poll transport once; the existing typed H1 entry does not. No
  socket or connection-close operation escapes through this facade.
- `request()` borrows validated method, raw target, path/query, optional
  request scheme, authority, regular headers, optional declared length and
  protocol. An origin-form H1 request need not carry a scheme. Scheme is not
  evidence of TLS. H1 checks absolute authority against Host; H2 validates
  `:authority`/Host and joins cookie crumbs. `peer()` is the TCP peer.
- `read` returns a piece; zero for a nonempty destination means EOF. Inspect
  `trailers()` then. First read handles `100-continue`. A pending data read
  takes no bytes; cancelling `read_to_end` loses the collected prefix. The
  default body limit is 1 MiB. `limit_body` and `read_to_end` only lower the
  remaining allowance. A declared excess or a probe past the allowance tries
  413 before commitment. The H2 machine independently cancels DATA beyond
  1 MiB, so raising the H1 limit does not raise H2's ceiling. A reset can
  preclude an HTTP error response.
- `respond` sends the existing `Response`. For a stream use `start(status,
  headers, length)`, `write` and explicitly `finish`, or for unknown length
  `finish_with_trailers`. HEAD suppresses data. Fixed lengths are checked.
  H2 waits for a flush receipt per command, at most 8 KiB of DATA at a time;
  an empty final DATA needs no window credit. Read consumption returns credit.
  This is backpressure, not a bound on memory a handler allocates itself.
- Early H1 replies drain within the existing limits or close. H2 flushes
  END_STREAM before cancelling unread input with NO_ERROR. Never retry a
  cancelled write (including an interim response): a prefix may be visible.
  A broken H1 write loses the connection; a dropped pending H2 send closes
  that stream's mailbox. A peer reset requests child cancellation. Missing
  replies normally become 500; errors after commitment can truncate. Unlike
  H1, H2 does not implicitly finish an unfinished streaming response on return.

## Limits, clock and shutdown

One call to `serve_requests` owns one accept loop and one protocol budget.
Both protocols share the same connection semaphore (default 1,024), runtime
capacity, handshake deadline (10 s), monitor, abort and shutdown tokens. A
seat is held from acceptance through destruction. The budget is charged after
setup, before parsing. It is not shared across separate calls/listeners.

- Reserve 5 MiB per connection on either path, **not** an eager allocation.
  The 512 MiB server budget therefore admits at most 102 otherwise idle
  protocol connections, fewer when streams retain bytes. H1 conservatively
  holds its reservation with the transport. H2 charges additional heads,
  buffers and commands against the same ledger and a 16 MiB connection cap.
  Exhaustion rejects a connection or refuses new streams before dispatch.
  This is protocol accounting, not an RSS guarantee: custom H1 limits, TLS,
  kernel buffers, tasks and application allocations need independent sizing.
- Keep the [driver limits](http2-design.md#proposed-defaults-and-boundary-tests),
  including 100 streams, 127 child slots, 1 MiB queued output, 10 s for
  preface/partial frames, 60 s idle and 300 s absolute stream lifetime.
  H2 timers and rate limits are fixed, not aliases for H1 parser options.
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
  `ServeConfig::abort` cuts grace short. `ServeReport` describes connections,
  not individual streams. The driver aborts children on teardown. It cannot
  interrupt blocking user code or join arbitrary tasks started by a handler.
  H2 transport EOF and protocol failures currently share coarse failure
  reporting; do not interpret `failed` as a count of malformed requests.

## Evidence and owner decisions

The [loopback tests](../crates/ritsu-compat/tests/requests.rs) use the locked
hyper client, real TCP and TLS with a test CA. They check the negotiated
protocol and exact 9,000-byte echo, cleartext early replies, limits, trailers,
absent ALPN and two simultaneous TLS handlers finishing on shutdown.

```sh
cargo +stable test --locked -p ritsu-compat --features unstable-h2 --test requests
cargo +stable test --locked -p ritsu-compat --features hyper --test h2_driver
cargo +stable test --locked -p ritsu-http --lib
```

These are tests, not proofs or timings. The [seven h2spec differences](http2-design.md#h2spec-differences)
remain. No new dependency, client, HTTP/3 support or default change.

1. Replace typed exchanges? **No.** Keep this facade experimental until
   migration, error reporting and H1 overhead are reviewed.
2. Allow absent ALPN? **Yes for mixed HTTP endpoints only.** Require explicit
   h2 for HTTP/2. Keep cleartext prior knowledge on a dedicated listener.
3. Raise capacity or add RPC profiles? **Not yet.** Start with bounded web
   requests. Measure retained H1 memory before relaxing its conservative
   reservation, and test saturation and idle timer cost in CI.
4. Is parity enough? **Only for a demonstrated resource guarantee.** Apply
   the linked gate against both hyper arms and unchanged H1 before shipping.
