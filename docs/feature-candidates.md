# Public feature candidates

On 2027-01-02 the owner decided that small conveniences are not conditions for
1.0. Build only additive changes of roughly 60 lines or fewer that replace
code in a repository example or in the Mini-Redis port, with no dependency,
unsafe code or new setting. The snippets in “Today” show the baseline before
this pass; “With the addition” is illustrative where an API is still open.
Effort is a source-based estimate, not a measurement. Release gates, accepted
breaking changes and internal experiments stay in the [release checklist](one-zero.md),
[API review](api-review.md), [roadmap](plan.md) and [decision log](decisions.md).

## Small API additions

| Candidate | Today | With the addition | Evidence | Effort, freeze risk and state |
| --- | --- | --- | --- | --- |
| JSON bytes response | `Response::new(status).header("content-type", "application/json")?.body(bytes)` | `Response::json_bytes(status, bytes)` | HTTP crate's timed lookup and demo quota route; ranked API review | Small; low risk because the input is explicitly already encoded, not validated or serialized. Built in this pass. |
| Split a WebSocket over TCP | `socket.into_split(TcpStream::into_split)` | `socket.into_tcp_split()` | WebSocket client and relay; ranked API review | Small; low risk because it delegates to the existing owned split, with no parallel family of transport methods. Built in this pass. |
| Checked rate limiter construction | `if period.is_zero() { return Err(InvalidRate); }` then `RateLimiter::with_clock(clock, capacity, period)` | `RateLimiter::try_with_clock(clock, capacity, period).ok_or(InvalidRate)?` (possibly `try_new` for the system clock) | API review's hypothetical configuration loader. The demo computes a period from requests per second and also needs it for idle eviction. | Small; low freeze risk, but no example has a fallible constructor pattern to replace. The demo now rejects rates above one token per nanosecond at configuration load; it still needs the period for eviction. Deferred. |
| Distinguish empty from closed in the HTTP monitor | `while let Some(event) = events.try_recv() { observe(event); }`; `events.recv().await` detects closure | `match events.try_recv_result() { Ok(event) => observe(event), Err(Empty) => retry_later(), Err(Closed) => stop() }` | API review; the demo awaits events while running and drains whatever is buffered at shutdown | Small as an additive method, but it freezes another receive method and error contract. The demo deliberately treats both outcomes alike when polling. Deferred; keep `try_recv` returning `Option`. |
| Redacted broadcast endpoint `Debug` | Omit endpoint derives or describe the endpoint manually | `#[derive(Debug)]` on an application struct containing the endpoint | Mini-Redis's initial unsupported derives | Small; choose output that does not expose payloads. No remaining port code to simplify. Deferred. |

## Larger or policy-dependent additions

| Candidate | Today | With the addition | Evidence | Effort, freeze risk and state |
| --- | --- | --- | --- | --- |
| Rotating selection order | Alternate `race(commands, messages)` and `race(messages, commands)` under an outer shutdown-first `select!` | An opt-in rotating selection among data branches | Mini-Redis flood trial and [migration recipe](coming-from-tokio.md#first-programs) | Medium; specify ties, branch disabling and cancellation. The two-branch port already alternates; do not change source-order polling by default. Deferred. |
| Bounded native buffered writer | Maintain a `Vec` and bypass it for bulk writes, or `tokio::io::BufWriter::new(Compat::new(stream))` | `ritsu::io::BufWriter::with_capacity(n, stream)` with an explicit `flush().await?` | Mini-Redis's coalesced writes | Medium; partial-write, flush, drop and cancellation semantics would become public. Wait for a second native protocol. No generic `BufMut` or typed writer family proposed. |
| Generic framed I/O or keyed stream aggregation | Keep `Framed` over `Compat`, use bounded `BufReader::read_until`, or keep `tokio_stream::StreamMap` for subscriptions | A native codec adapter or stream map | Tokio migration guide and Mini-Redis subscriptions | Large; freezes codec buffering or keyed scheduling semantics. Existing adapters suffice; not planned. |
| Address convenience | `TcpStream::connect(addr).await?`, `TcpStream::connect_host(fs, host, port, limit).await?`, or resolve ordered fallbacks on the blocking pool as Mini-Redis does | A bind/connect accepting names directly | Mini-Redis CLI and Tokio migration | Medium; resolution, fallback order, ownership and deadlines are observable. No new address trait or implicit resolution planned. |
| Worker test clock inheritance | `spawner.spawn(clock.scope(task))?` in each task that reads virtual time | Set a runtime clock or pass a test macro option once | Mini-Redis TTL fixture | Large; changes clock propagation and risks losing a real-time watchdog. No stable feature, implicit inheritance or extra timer alias planned. |
| Tracing integration | Sample `ritsu::diagnostics::snapshot()` and emit application logs | Attach a subscriber for runtime events | Guide's current limits; no example asks for it | Large; needs an event schema, integration boundary and overhead policy. Deferred. |
| Resolved address filter for `TcpConnector` | Implement `Connect`: resolve, reject disallowed addresses, and dial only checked addresses on every connect, including redirects | `TcpConnector` with an explicit address policy | Release-readiness review and [design review](security-design.md#what-a-program-has-to-do-itself) | Medium; ordering, retries and enforcement must be tested without loosening the current boundary. Deferred. |
| Panic containment in `LocalExecutor` | Run isolated work on `Runtime`, not `LocalExecutor::run_until` | Local task panics report failure without unwinding the local run | Release-readiness review and [design review](security-design.md#what-a-program-has-to-do-itself) | Large; changes observable panic and cleanup behavior on a separate executor. Owner decision; not this pass. |
| TLS server ALPN default | Set `cfg.alpn_protocols = vec![b"http/1.1".to_vec()]` for an HTTP/1-only server | An HTTP-specific helper or default offering `http/1.1` | Status and [protocol audit](security-protocols.md) | Medium; changing a general-purpose config would affect non-HTTP clients. Owner decision; no default change here. |
| Per-address connections and total client request time | Apply admission at the application boundary; wrap request and body in `time::timeout(total, work)` | Opt-in per-address admission and a client request deadline | Status and [protocol audit](security-protocols.md) | Medium to large; adds settings and must specify identity, redirects, body reads and drain. Owner decision; not this pass. |
| Lifetime budgets and tenant isolation | Carry an application permit in a handler and transfer it with an upgraded socket | Opt-in tenant keys and budgets for tasks, bytes, jobs and time, with a reserve before authentication | Release-readiness review, status and [fair admission](fair-admission.md) | Large; overload policy and ownership cross layers. Owner decision; never a small convenience. |
| Native HTTP/2 client | The [supported 1.0 client](http2-gate.md#client-for-10) is Hyper through `ritsu-compat`. | A native HTTP/2 client and pool | [Client scope and decision](http2-gate.md#client-for-10) | Large; needs peer SETTINGS bounds, origin isolation and cancellation, retry and GOAWAY contracts. Not a 1.0 requirement. |
| HTTP/2 and HTTP/3 server follow-ons | Use Hyper over `ritsu-compat` for supported HTTP/2 serving; native `serve_requests` is experimental. HTTP/3 has no stable transport here. | `serve_requests(listener, spawner, config, stop, setup, handler)` with a stable `RequestExchange<S>` contract; later a Quinn-backed HTTP/3 transport | Release-readiness review, status and decision 0204 | Large; depends on the [server adoption gate](one-server.md) and [HTTP/3 feasibility](http3-feasibility.md). RFC 8441 is outside the server trial. No new transport or changes to the listener here. |

## Existing solutions, not new API

- Bound an HTTPS batch with `buffered(requests, limit).await` instead of manually
  joining whenever `jobs.len()` reaches the limit. Keep status checks and body
  consumption inside each future. No HTTP-specific scheduler.
- Pin `signal::ctrl_c()` once for SIGINT; use `signal::Termination::new()?.recv()`
  when SIGTERM also stops the service. Neither is a new shutdown helper.
- Map submission errors with `.map_err(|e| e.kind())?` if the rejected future
  can be discarded. Decision 0467 shipped this; keep `into_inner()` for recovery.
- Keep the existing distinctions between shutdown notification, application
  drain and runtime shutdown. The port does not need another shutdown API,
  ambient Tokio driver or blocking client runtime mode.
