# ritsu-http

HTTP/1.1 over Ritsu byte streams. Experimental, like the rest of Ritsu.

Enable `unstable-h2` for `requests::serve_requests`: one handler for HTTP/1.1
and HTTP/2. TLS setup passes the negotiated ALPN (`h2`, `http/1.1`, or absent
for HTTP/1.1). Cleartext defaults to HTTP/1.1 in the examples and requires
`--h2-prior-knowledge` to select HTTP/2 on `hello_server` or `kv_server`.
HTTP/1.1 WebSocket upgrades are available through `ritsu-ws/unstable-h2`.
There is no h2c Upgrade, extended CONNECT or HTTP/2 client in this crate.

The `proto` module is a pure incremental parser and encoder. It is the crate
`ritsu-http-proto`, which has no dependencies and no I/O. `ritsu-ws` reads its
handshakes with it too.

## Strictness

The parser rejects anything that two implementations could frame differently:

- Bare CR or LF, whitespace before a colon, folded header lines
- Differing Content-Length values, or any value that is not a plain decimal
  number below 2^64. Identical repeated values collapse
- Content-Length together with Transfer-Encoding, in both directions
- Any Transfer-Encoding other than a single `chunked`, or one on HTTP/1.0
- Missing, repeated or malformed Host, or one that contradicts an absolute URI
- Whitespace around chunk sizes, malformed or oversized chunk extensions,
  and trailers that affect framing, routing or authentication

One empty line before a request is skipped. A status line may omit the space
before an empty reason. Every line, count and total has a limit in `Limits`.

The encoder accepts only validated names, values, methods and targets. The
library alone writes the connection and framing fields.

## Paths

Choose a resource by `RequestHead::path()`, not by the field `target`. A client may
send `GET http://host/admin` instead of `GET /admin`, and both have the path `/admin`.

| Sent | What ritsu does |
| --- | --- |
| A whole URI | Requires that it names the same host as `Host`. `path()` removes scheme and host |
| A query | `path()` ends before it and `query()` returns it |
| No path, as in `http://host?a` | `path()` is `/` |
| Spaces, control bytes, bytes above ASCII or `#` | Answers 400 |
| `%61`, `%2F`, `%2e%2e` | Nothing. The path stays encoded |
| `/a/../b`, `/./b` | Nothing on the server. The client removes such segments in `Url::parse` and `Url::join`, also with `%2e` for a dot |
| `//b`, `/b/`, `/B` | Nothing. They differ from `/b` |

Proxies and file systems may treat these spellings as equal, so ritsu does not guess.
The application must:

- Accept known paths and refuse the rest. A rule such as "refuse `/admin`" misses
  `//admin` and `/%61dmin`, which a later step may turn into `/admin`
- Decode a segment once, if at all, after splitting the path at its slashes. Then
  check the result again, because it can contain `/`, `..`, `\` or a zero byte
- Never join a path from a request to a directory
- Not put a path at the start of a `Location`. `//evil.example` there is another host

`ritsu-demo` does this. Its `route()` compares whole paths. `valid_name()` accepts a
name of letters, digits, `-` and `_` only, so an encoded or dotted name is refused
before it reaches a file. The test `hostile_requests_are_refused` lists the attempts.

## Credentials in logs

Debug output hides the values of Authorization, Proxy-Authorization, Cookie,
Set-Cookie, Sec-WebSocket-Protocol and names passed to `Headers::mark_sensitive`.
Browser clients sometimes send tokens in Sec-WebSocket-Protocol. Debug also hides
the query of targets and URLs and shows only the body length. Everything else is visible, so
mark a field such as `X-Api-Key` that carries a secret of your own.

## Dependencies

`ritsu` and `ritsu-http-proto`. The types of the `http` crate were considered.
They would need conversions around the limits and the managed fields here,
so an adapter can be added when a client needs one.

## Server connections

`ServerConnection` serves any stream with Ritsu's `AsyncRead` and `AsyncWrite`.
A handler is an async function that takes an `Exchange` by value:

```rust
use ritsu_http::{proto::Status, Error, Exchange, Response};
use ritsu::io::{AsyncRead, AsyncWrite};

async fn hello<S: AsyncRead + AsyncWrite>(mut exchange: Exchange<S>) -> Result<(), Error> {
    let body = exchange.read_to_end(64 * 1024).await?;
    let text = format!("received {} bytes\n", body.len());
    exchange.respond(Response::text(Status::OK, text)).await
}
```

The exchange owns the connection while the handler runs, so reads and writes
can alternate without splitting the stream. Dropping it returns the
connection. Requests on one connection are handled strictly in order.

| Situation | Behavior |
| --- | --- |
| Request body left unread | Discard up to `max_drain_bytes`, otherwise close |
| `Expect: 100-continue` | Permission is sent on the first read. A response without a read closes the connection |
| HTTP/1.0 | Close by default, honor `keep-alive`, never send chunks or interim responses |
| Malformed request | One error response, then close |
| Handler fails or panics before responding | 500, or the status matching a failed body read, then close |
| Handler fails after starting a response | Truncate the response and close |
| Shutdown token cancelled | Requests that have started or arrived are answered with `Connection: close`. Idle connections close |
| Upgrade offered | Ignored unless the handler calls `upgrade` |
| Connection ends | Half-close, then discard input until the client closes, for up to `drain_timeout` after the last response |
| CONNECT | 501, then close |

Closing an idle connection races with a request on its way, which HTTP/1.1
cannot prevent. A first-byte read that completes in the poll that observes idle
expiry wins; an elapsed idle timer does not trigger a separate look. Graceful
shutdown still looks once more for an arrived request. The server protects the
last response for the rest of `drain_timeout`, so a connection that was idle
for longer adds no delay. nginx offers `keepalive_min_timeout` for a similar
purpose. A client whose request was lost sees the connection end without a
response and may repeat an idempotent one. `Client` does so.

Timeouts cover the wait for a request, the whole head, each body read and
each write. A request body is limited to 1 MiB by `max_body_bytes`. It must
average 240 bytes per second after 30 seconds of waiting, and a client must take
a response at the same rate. A whole body may take 10 minutes. Only time spent
waiting for the client counts.

After an hour, `max_connection_age`, the next response carries
`Connection: close` and the connection ends after it. Nothing is cut off: a
download, a long poll or a stream of events continues to its end, and an upgraded
connection has no greatest age. There is no limit for the number of requests,
because the age already ends a connection that is never idle.

Together these limits bound how long a hostile client can hold its place: 84 minutes
with the defaults, small responses and quick handlers, more otherwise. See the
[formula and what removes the bound](https://github.com/mkusaka/ritsu/blob/main/docs/overload.md#how-long-a-connection-keeps-its-seat).

Defaults of other servers, from their documentation on 2026-12-30:

| Limit | Ritsu | [nginx](https://nginx.org/en/docs/http/ngx_http_core_module.html) | [Go net/http](https://pkg.go.dev/net/http#Server) | [hyper 1.13](https://docs.rs/hyper/1.13.1/hyper/server/conn/http1/struct.Builder.html) |
| --- | --- | --- | --- | --- |
| Age of a connection | 1 hour | 1 hour, `keepalive_time` | No setting | No setting |
| Requests per connection | None | 1000, `keepalive_requests` | No setting | No setting |
| Wait for the next request | 60 s | 75 s | None, `IdleTimeout` | Part of the 30 s for the head ([source](https://docs.rs/hyper/1.13.1/src/hyper/proto/h1/conn.rs.html)) |
| Request head | 10 s | 60 s | None, `ReadHeaderTimeout` | 30 s, only with a timer |
| Whole request body | 10 minutes | None, 60 s between two reads | None, `ReadTimeout` covers head and body | No setting |

When a handler fails before responding, the last failed read of the body
decides the status: 413 after `Error::BodyTooLarge`, 408 after a timeout, 400
after malformed chunks. Any other failure gives 500, whatever error the handler
returns.

Before waiting for the next request, the connection releases empty buffers
larger than 1 KiB in each direction. It keeps any unread bytes. Waiting
without allocating another input buffer needs a stream with its own
`AsyncRead::read_append`, as sockets and TLS streams have. Other streams get a
buffer of 8 KiB for each wait.

### Errors at the handler boundary

Label the dependency with `Phase::Application` before `?` converts an elapsed
timer to the generic `Phase::Application("application")`. Protocol deadlines
have their own variants, such as `Phase::ResponseHead`. Match with a fallback
for future phases. Convert the job error separately so it keeps its source.

```rust
use ritsu::{blocking, io::{AsyncRead, AsyncWrite}, time::timeout};
use ritsu_http::{Error, Exchange, Phase, Response, proto::Status};
use std::time::Duration;

async fn quota<S: AsyncRead + AsyncWrite>(mut ex: Exchange<S>) -> Result<(), Error> {
    let job = blocking::spawn(|| std::env::var("QUOTA"));
    let value = timeout(Duration::from_secs(1), job).await
        .map_err(|_| Error::Timeout(Phase::Application("quota lookup")))?
        .map_err(Error::other)?
        .map_err(Error::other)?;
    ex.respond(Response::text(Status::OK, value)).await
}
```

### Streaming a file in either direction

For a GET, finish the response after EOF. For a PUT, write to a temporary
file and publish it only after success. `Exchange` has its own methods;
`File::write_all` copies each borrowed chunk into a file job. Cancelling the
upload does not roll back a write to the temporary file.

```rust
use ritsu::{fs::File, io::{AsyncRead, AsyncWrite}};
use ritsu_http::{Error, Exchange, proto::{Headers, Status}};

async fn download<S: AsyncRead + AsyncWrite>(mut ex: Exchange<S>, mut file: File<'_>)
    -> Result<(), Error> {
    ex.start(Status::OK, Headers::new(), None).await?;
    let mut buf = [0; 8192];
    loop {
        let n = AsyncRead::read(&mut file, &mut buf).await?;
        if n == 0 { break; }
        ex.write(&buf[..n]).await?;
    }
    ex.finish().await
}

async fn upload<S: AsyncRead + AsyncWrite>(ex: &mut Exchange<S>, file: &File<'_>)
    -> Result<(), Error> {
    let mut buf = [0; 8192];
    loop {
        let n = ex.read(&mut buf).await?;
        if n == 0 { return Ok(()); }
        file.write_all(&buf[..n]).await?;
    }
}
```

### Facing untrusted clients

**Changed:** a request body used to be unlimited unless the handler called
`limit_body`. Now every read beyond `ServerConfig::max_body_bytes` fails with
`Error::BodyTooLarge` and the client gets 413, also in `read_to_end` with a larger
argument. Chunked bodies are counted by their decoded bytes. To accept more:

- Call `exchange.limit_body(bytes)` in the routes that need it
- Or set `max_body_bytes` to another size for the whole server
- Set it to `None` to have no limit, for example for endless uploads

Raise `body_total_timeout` as well for large uploads. Its 10 minutes need
14 kbit/s for 1 MiB, but 1.4 Mbit/s for 100 MiB. It holds for the whole server,
and the smallest rate still applies without it.

The defaults are meant for this case, so there is no separate preset. Set
`min_body_rate` to `None` for interactive request bodies that pause, and
`min_response_rate` to `None` for clients that pause while receiving. The
following remain
the responsibility of the application:

- Choose a smaller limit where a route needs less than `max_body_bytes`, as the
  argument of `read_to_end` or with `limit_body`. The limit is per request,
  not a bound on total memory use.
- Bound the time of a handler. The timeouts here only cover waiting for the
  client
- Limit connections and requests per client address. `max_connections` is shared
  by all clients, so one address can use it up unless `max_connections_per_peer`
  is set, see [Listening](#listening). Requests are not limited

## Upgrades

Validate the method, target and headers before calling `exchange.upgrade`.
For WebSocket, use [ritsu_ws::http::accept](https://github.com/mkusaka/ritsu/blob/main/crates/ritsu-ws/README.md#behind-an-http-server)
with the `http` feature. It handles both rejection and the protocol switch.

`upgrade` answers 101 and returns an `Upgraded` stream, which first yields any
bytes received after the request. The client side is
`ClientConnection::upgrade`, and `ClientConnection::connect` for tunnels. Both
consume the connection and return it if the server refuses.

A handler may hand the upgraded stream on and return. Its socket still counts
toward `max_connections`, and toward the limit of its address, until it is
closed. With many long sessions, raise `max_connections` to hold them and the
ordinary requests, and leave headroom in descriptors.

## Listening

[hello_server](examples/hello_server.rs) takes an address and an optional
lifetime in seconds. Pass `127.0.0.1:8080 30` to see it drain after 30 seconds.
For a signal instead of a timer, copy [kv_server](examples/kv_server.rs) and
enable `ritsu/signal` on Unix. Cancel the server token first, await the report,
then shut down the runtime. Reversing the order can cancel active requests.

`serve` accepts from a `ritsu::io::TcpListener` and runs each connection as a
task on a `ritsu::runtime::Spawner`. `serve_with` first converts each stream
inside its own task, which suits a TLS handshake.

- At most `max_connections` sockets are open at once, handed-out ones included.
  Others wait in the listen backlog
- `max_connections_per_peer`, unset by default, closes at once what one address,
  or one IPv6 /64, opens beyond it. Behind a proxy all clients share one address:
  leave it unset there. [What it does not do](https://github.com/mkusaka/ritsu/blob/main/docs/fair-admission.md#a-limit-for-each-address)
- Running out of descriptors or memory delays the next accept, from
  `min_backoff` first, then doubling up to `max_backoff`. Open connections continue
- A runtime at capacity delays an accepted connection instead of dropping it
- `ServeConfig::monitor` counts open connections and running requests, and
  `Monitor::with_events` also queues every failure with the address of the
  client, the stage it reached and the error. The server does not wait for
  space, but can call the receiver's waker. Events that do not fit are dropped and counted
- Cancelling the token stops accepting and waits up to `grace` for active
  requests. The remaining handlers are then dropped and counted as aborted.
  Cancelling `abort` ends that wait early, so several servers and other work can
  share one deadline
- A handler that blocks its thread cannot be dropped. `serve` waits for `cleanup`
  after the grace period, then returns with the addresses of such connections in
  `ServeReport::running`. End the runtime with `shutdown_timeout` or
  `shutdown_graceful`, which name the worker. Dropping it would wait forever.
  Await `serve` in `Runtime::block_on`, not on a worker that a handler can block
- Several listeners take one call each, with the same token and monitor. Cancel
  the token when any call returns

## Client

`ClientConnection` sends one request at a time on any stream. `Client` adds a
pool of idle connections per origin and opens streams through the `Connect`
trait. `TcpConnector` supports only http. A TLS connector must verify the host
of an https origin itself.

- A connection returns to the pool when its response is dropped after the body
  was read to the end. Extra bytes after a response retire it
- A used connection sends again only if its stream can tell that no input is
  waiting. Some adapted streams cannot, among them most of those of
  `ritsu-compat`; over them every request of the pool opens a connection, and a
  second send on a `ClientConnection` fails
- A request is repeated once at most, on a new connection, and only if the
  method is idempotent and a reused connection closed before any response byte
- Redirects are returned unless `max_redirects` allows following them. Only an
  allowlist of harmless fields reaches a different origin. A redirect from
  https to http, or one that would send a body to another origin, is returned
- A `Body` is held in memory or produced by a `ritsu::stream::Stream` while it
  is sent. The response is received at the same time. If it ends first,
  `finish_request` sends the rest and dropping the response abandons it
- `max_connections_per_origin` and `max_connections` bound open connections,
  including idle ones. Requests wait in order first for their origin, then
  for a global place. Dropping a waiting request gives up its place
- URLs with user information are rejected. Characters outside ASCII must be
  percent-encoded by the caller

### Bounded GET

`get` stops at the head. Give each attempt one second through the last
body byte (at most 4096 body bytes), and both attempts together 1500 ms
including backoff. Two counts the initial call and one retry, not two retries.
A fresh client per attempt has no reused connection to replay on and follows
no redirects. With a shared pool, a stale-connection replay would count as
part of the same attempt.

```rust
use ritsu::time::{Backoff, Retry, timeout};
use ritsu_http::{Client, ClientConfig, Error, TcpConnector, proto::Status};
use std::{num::NonZeroU32, time::Duration};

async fn fetch(url: &str) -> Result<Vec<u8>, Error> {
    let client = Client::new(TcpConnector::new(), ClientConfig::default());
    let mut response = client.get(url).await?;
    if response.head().status != Status::OK {
        return Err(Error::other("expected 200 OK"));
    }
    response.read_to_end(4096).await
}

async fn get(url: &str) -> Result<Vec<u8>, Error> {
    let delay = Backoff::exponential(Duration::from_millis(25), Duration::from_millis(100));
    Retry::new(NonZeroU32::new(2).unwrap(), delay)
        .deadline(Duration::from_millis(1500))
        .run_if(
            |e| matches!(e, Error::Timeout(_) | Error::Io(_) | Error::UnexpectedEof),
            |_| async { timeout(Duration::from_secs(1), fetch(url)).await? },
        ).await.map_err(Error::other)
}
```

### Retry a busy GET once

A 503 is an HTTP response, not an I/O failure. For a service that permits
short retries, read even the busy body within the cap and retry only that
status. A large body, timeout or other status stops the sequence. Do not
apply this policy to writes that the server might already have accepted.

```rust
use ritsu::time::{timeout, Backoff, Retry, RetryError};
use ritsu_http::{proto::Status, Client, ClientConfig, Error, TcpConnector};
use std::{num::NonZeroU32, time::Duration};

#[derive(Debug)]
enum Failure { Busy, Http(Error) }

async fn attempt(url: &str) -> Result<(Status, Vec<u8>), Error> {
    let client = Client::new(TcpConnector::new(), ClientConfig::default());
    let mut response = client.get(url).await?;
    Ok((response.head().status, response.read_to_end(4096).await?))
}

# ritsu::LocalExecutor::new().run_until(async {
# use ritsu::io::TcpListener;
# use ritsu_http::{ServerConnection, Response};
# let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
# let address = listener.local_addr().unwrap();
# let server = async {
#     for (status, body) in [(Status::SERVICE_UNAVAILABLE, "busy"), (Status::OK, "ok")] {
#         let (stream, _) = listener.accept().await.unwrap();
#         ServerConnection::new(stream, Default::default()).run(&|mut exchange| async move {
#             exchange.respond(Response::text(status, body)).await
#         }).await.unwrap();
#     }
# };
async fn get(url: &str) -> Result<Vec<u8>, RetryError<Failure>> {
    let delay = Backoff::exponential(Duration::from_millis(25), Duration::from_millis(100));
    let mut retry = Retry::new(NonZeroU32::new(2).unwrap(), delay)
        .deadline(Duration::from_millis(1500));
    retry.run_if(|e| matches!(e, Failure::Busy), |_| async {
        let (status, body) = timeout(Duration::from_secs(1), attempt(url)).await
            .map_err(|e| Failure::Http(e.into()))?.map_err(Failure::Http)?;
        match status {
            Status::OK => Ok(body),
            Status::SERVICE_UNAVAILABLE => Err(Failure::Busy),
            _ => Err(Failure::Http(Error::other("expected 200 OK"))),
        }
    }).await
}
# let client = async {
#     assert_eq!(get(&format!("http://{address}/")).await.unwrap(), b"ok");
# };
# timeout(Duration::from_secs(5), ritsu::future::join(server, client)).await.unwrap();
# });
```

### Sending and receiving on one stream

Reads and writes both borrow the whole stream. The client therefore tries each
direction once and then waits in the one that moved last, switching after 2 to
64 ms without progress. This needs a stream where a dropped read loses no input
and a dropped write accepted no bytes, and where a read can finish while output
is blocked. Ritsu sockets qualify. A stream that sends blocked output before
reading, as some TLS implementations do, can still stall.
`ConnectionConfig::write_stall_timeout` bounds how long a blocked write goes
without progress. Until the response head is complete only output counts, so a
server that reads nothing cannot keep the request with a slow head. Each call
that reads the response body starts the limit anew, which keeps a slow
full-duplex exchange alive. It does not limit a productive upload or time spent
waiting for its body source.

## Current limits

- No CONNECT on the server, and no proxies, compression or cookies
- A stream whose `close_write` is unsupported can still lose the end of a
  response if the client sends more input while the server closes

## Examples

Run these from the source workspace. Use a second terminal for the client.

```sh
cargo run -p ritsu-http --example hello_server -- 127.0.0.1:8080
cargo run --release -p ritsu-http --example http_load -- 10000 16
cargo run --release -p ritsu-http --example http_load -- 10000 16 127.0.0.1:8080
```

`http_load` sends a fixed number of requests and checks each response status and body.

`kv_server` is a small key-value service with routing, size limits, bounds on
slow clients and graceful shutdown on Ctrl-C or SIGTERM. The test
`tests/soak.rs` runs it with misbehaving clients and checks that descriptors
and tasks return to their initial number. `RITSU_HTTP_SOAK_ROUNDS` extends it.

## Tests with generated input

`tests/properties.rs` checks that any split of an input gives the same result,
that limits hold, and that a message survives encoding and parsing. Set
`PROPTEST_CASES` for more cases than the default 256. Commit a failing case that
appears in `tests/properties.regressions`.

The targets in [fuzz](https://github.com/mkusaka/ritsu/tree/main/fuzz) check the same properties under libFuzzer.
`http_client` sends two requests with redirects to servers with hostile bytes. It checks
that no response answers another request and that no credential reaches another origin. They
need `cargo-fuzz` and a nightly compiler:

```sh
bash scripts/fuzz.sh 60               # every target for a minute
bash scripts/fuzz.sh 600 http_request
```

An input that made a target fail belongs into `fuzz/corpus`, which the tests run with
the stable compiler, for `http_client` in `tests/client_exchanges.rs`.
